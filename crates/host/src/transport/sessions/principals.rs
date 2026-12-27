//! Optional private project credentials. Read locks span command admission through
//! commit. A policy replacement invalidates affected leases before becoming active.
use super::*;
use devdesk_core::{InvocationContext, ProjectGrant, ProjectRole};
use devdesk_core::{Membership, extension_runtime::now};
use devdesk_domain::configuration_hash;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Seek},
    sync::{RwLock, RwLockReadGuard},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credential {
    subject_id: String,
    key_sha256: String,
    grant: ProjectGrant,
    membership: Option<Membership>,
}
impl Credential {
    fn assignment(&self) -> Option<&str> {
        self.membership.as_ref().map(|m| m.id.as_str())
    }
    fn active(&self) -> bool {
        self.membership.as_ref().is_none_or(|m| m.active(now()))
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    revision: u64,
    subjects: Vec<Credential>,
    #[serde(skip)]
    digest: String,
}
pub(super) struct Directory {
    path: PathBuf,
    policy: RwLock<Policy>,
    journal: Mutex<File>,
}
fn invalid() -> Error {
    err(
        "principal_policy_invalid",
        "项目授权文件无效、权限过宽或版本过期",
    )
}
fn denied() -> Error {
    err("permission_denied", "项目授权已撤销或权限不足")
}
fn storage(_: io::Error) -> Error {
    err("audit_unavailable", "身份审计文件不可用")
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
impl Policy {
    fn read(path: &Path, sessions: &Sessions) -> Result<Self> {
        let meta = fs::symlink_metadata(path).map_err(|_| invalid())?;
        if !meta.is_file() || meta.len() > 1024 * 1024 {
            return Err(invalid());
        }
        private(&meta).map_err(|_| invalid())?;
        let raw = fs::read(path).map_err(|_| invalid())?;
        let mut policy: Policy = serde_json::from_slice(&raw).map_err(|_| invalid())?;
        if policy.revision == 0 {
            return Err(invalid());
        }
        let reserved = [
            sessions.operator.subject.as_str(),
            "read-only-client",
            "local-engine",
        ];
        let mut subjects = BTreeMap::new();
        let mut postings = HashSet::new();
        let mut keys = HashSet::from([digest(sessions.operator_key.as_bytes())]);
        if let Some(client) = &sessions.client_key {
            keys.insert(digest(client.as_bytes()));
        }
        for credential in &policy.subjects {
            let key = &credential.key_sha256;
            let identity = credential.membership.as_ref().map(|m| {
                (
                    &m.source,
                    matches!(
                        credential.grant.role,
                        ProjectRole::Service | ProjectRole::ReleaseExecutor
                    ),
                )
            });
            if !valid_subject(&credential.subject_id)
                || reserved.contains(&credential.subject_id.as_str())
                || subjects
                    .insert(&credential.subject_id, identity)
                    .is_some_and(|prior| prior.is_none() || prior != identity)
                || !postings.insert((&credential.subject_id, credential.assignment()))
                || key.len() != 64
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                || !keys.insert(key.clone())
            {
                return Err(invalid());
            }
            InvocationContext::project_member(
                credential.subject_id.clone(),
                credential.grant.clone(),
                credential.membership.clone(),
            )?;
        }
        policy.digest = digest(&raw);
        Ok(policy)
    }
    pub(super) fn authenticate(&self, presented: &str) -> Option<Principal> {
        validate_key(presented).ok()?;
        let hash = digest(presented.as_bytes());
        let entry = self
            .subjects
            .iter()
            .find(|entry| matches_key(&entry.key_sha256, &hash) && entry.active())?;
        Some(Principal {
            subject: entry.subject_id.clone(),
            source: "local_principal",
            operator: false,
            grant: Some(entry.grant.clone()),
            membership: entry.membership.clone(),
            reviewers: None,
            channel: None,
        })
    }
    fn permits(&self, principal: &Principal) -> bool {
        principal.grant.as_ref().is_none_or(|grant| {
            self.subjects.iter().any(|entry| {
                entry.subject_id == principal.subject
                    && entry.grant == *grant
                    && entry.membership == principal.membership
                    && entry.active()
            })
        })
    }
}

impl Directory {
    fn open(path: PathBuf, sessions: &Sessions) -> Result<Self> {
        let parent = path
            .parent()
            .filter(|_| path.is_absolute())
            .ok_or_else(invalid)?;
        let meta = fs::symlink_metadata(parent).map_err(|_| invalid())?;
        if !meta.is_dir() {
            return Err(invalid());
        }
        private(&meta).map_err(|_| invalid())?;
        let policy = Policy::read(&path, sessions)?;
        let mut file_name = path.as_os_str().to_owned();
        file_name.push(".audit.jsonl");
        if let Ok(meta) = fs::symlink_metadata(&file_name) {
            if !meta.is_file() {
                return Err(invalid());
            }
            private(&meta).map_err(|_| invalid())?;
        }
        let mut options = OpenOptions::new();
        options.create(true).append(true).read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(file_name).map_err(storage)?;
        let mut revision = 0;
        for line in BufReader::new(&mut file).lines() {
            let row: Value =
                serde_json::from_str(&line.map_err(storage)?).map_err(|_| invalid())?;
            if row["action"] == "identity.policy" {
                revision = row["revision"].as_u64().ok_or_else(invalid)?;
                if policy.revision < revision
                    || (policy.revision == revision && row["digest"] != policy.digest)
                {
                    return Err(invalid());
                }
            }
        }
        let directory = Self {
            path,
            policy: RwLock::new(policy),
            journal: Mutex::new(file),
        };
        {
            let policy = directory.policy.read().map_err(|_| invalid())?;
            if revision != policy.revision {
                directory.record_policy(&policy)?;
            }
        }
        Ok(directory)
    }
    fn record_policy(&self, policy: &Policy) -> Result<()> {
        let grants = policy
            .subjects
            .iter()
            .map(|entry| json!({"subject_id":entry.subject_id,"grant":entry.grant,"membership":entry.membership}))
            .collect::<Vec<_>>();
        self.append(json!({"action":"identity.policy","revision":policy.revision,"digest":policy.digest,"result":"accepted","grants":grants}))
    }
    fn append(&self, mut row: Value) -> Result<()> {
        row["event_id"] = json!(Uuid::new_v4().to_string());
        row["time"] = json!(devdesk_core::extension_runtime::now());
        let mut bytes = row.to_string().into_bytes();
        bytes.push(b'\n');
        let mut journal = self.journal.lock().map_err(|_| invalid())?;
        journal
            .write_all(&bytes)
            .and_then(|()| journal.sync_data())
            .map_err(storage)
    }
    fn current(&self, sessions: &Sessions) -> Result<RwLockReadGuard<'_, Policy>> {
        let latest = Policy::read(&self.path, sessions)?;
        let current = self.policy.read().map_err(|_| invalid())?;
        if current.digest == latest.digest {
            return Ok(current);
        }
        drop(current);
        let mut policy = self.policy.write().map_err(|_| invalid())?;
        if policy.digest != latest.digest {
            if latest.revision <= policy.revision {
                return Err(invalid());
            }
            for next in &latest.subjects {
                if let Some(old) = policy.subjects.iter().find(|old| {
                    old.subject_id == next.subject_id && old.assignment() == next.assignment()
                }) && (old.key_sha256 != next.key_sha256
                    || old.grant != next.grant
                    || old.membership != next.membership)
                    && next.grant.version <= old.grant.version
                {
                    return Err(invalid());
                }
            }
            self.record_policy(&latest)?;
            sessions
                .state
                .lock()
                .map_err(|_| invalid())?
                .active
                .retain(|_, entry| {
                    let valid = latest.permits(&entry.lease.principal);
                    if !valid {
                        entry.revoke.send_replace(true);
                    }
                    valid
                });
            *policy = latest;
        }
        drop(policy);
        self.policy.read().map_err(|_| invalid())
    }
}

pub(crate) struct Admission<'a> {
    _policy: Option<RwLockReadGuard<'a, Policy>>,
}
impl Admission<'_> {
    pub(crate) fn principal(
        &self,
        lease: &Lease,
        method: &str,
        params: &Value,
    ) -> Result<Principal> {
        let mut current = lease.principal.clone();
        if let Some(policy) = &self._policy
            && matches!(
                method,
                "workflow.decision.request"
                    | "workflow.decision.resolve"
                    | "query.project_workflow_summary"
            )
        {
            let mut signers = Vec::new();
            for entry in &policy.subjects {
                if params["project_id"] == entry.grant.project_id
                    && entry.grant.effective(
                        entry.membership.as_ref(),
                        "workflow.decision.resolve",
                        now(),
                    )
                {
                    let actor = InvocationContext::project_member(
                        entry.subject_id.clone(),
                        entry.grant.clone(),
                        entry.membership.clone(),
                    )?;
                    signers.push(json!(actor.operator_identity()));
                }
            }
            current.reviewers = Some(signers);
        }
        Ok(current)
    }
}
impl Sessions {
    pub(crate) fn with_principals(mut self, path: Option<PathBuf>) -> Result<Self> {
        if let Some(path) = path {
            self.directory = Some(Directory::open(path, &self)?);
        }
        Ok(self)
    }
    pub(super) fn policy(&self) -> Result<Option<RwLockReadGuard<'_, Policy>>> {
        self.directory.as_ref().map(|d| d.current(self)).transpose()
    }
    pub(crate) fn admit(
        &self,
        lease: &Lease,
        method: &str,
        params: &Value,
        bridge: bool,
    ) -> Result<Admission<'_>> {
        let policy = self.policy()?;
        if !lease.valid() {
            return Err(denied());
        }
        if let Some(grant) = &lease.principal.grant {
            if bridge
                || (grant.role == ProjectRole::ReleaseExecutor
                    && method == "query.workflow_improvement"
                    && !matches!(
                        params["view"].as_str(),
                        Some("release_queue" | "release_work")
                    ))
                || (method == "query.project_workflow_summary" && params["view"] != "operations")
                || !grant.effective(lease.principal.membership.as_ref(), method, now())
                || params["project_id"] != grant.project_id
                || params["payload"]
                    .get("project_id")
                    .is_some_and(|project| project != &grant.project_id)
                || !policy.as_ref().is_some_and(|p| p.permits(&lease.principal))
            {
                return Err(denied());
            }
        } else if policy.is_some()
            && (matches!(
                method,
                "workflow.step.confirm"
                    | "workflow.step.approve"
                    | "workflow.step.human_review"
                    | "workflow.decision.resolve"
            ) || (method == "orchestration.input"
                && params["payload"]["approval_context"]
                    .as_array()
                    .is_some_and(|items| !items.is_empty())))
        {
            return Err(denied());
        }
        Ok(Admission { _policy: policy })
    }
    // Only typed metadata reaches the journal. Method, body, command ID and
    // error message may contain arbitrary user text, including credentials.
    pub(crate) fn audit(
        &self,
        principal: Option<&Principal>,
        action: &str,
        result: &str,
        request: Option<&Value>,
    ) -> Result<()> {
        let Some(directory) = &self.directory else {
            return Ok(());
        };
        let result = match result {
            "accepted"
            | "invalid"
            | "revoked"
            | "permission_denied"
            | "invalid_scope"
            | "invalid_params"
            | "principal_policy_invalid"
            | "revision_conflict"
            | "command_conflict"
            | "blocked"
            | "not_found" => result,
            _ => "failed",
        };
        let action = match action {
            "workflow.step.dispatch"
            | "workflow.pause"
            | "workflow.resume"
            | "agent.channel.configure"
            | "workflow.improvement.decide"
            | "workflow.improvement.experience"
            | "workflow.improvement.configure"
            | "workflow.improvement.rollback"
            | "workflow.improvement.release"
            | "identity.login"
            | "identity.logout"
            | "identity.authorize"
            | "workflow.decision.request"
            | "workflow.decision.resolve"
            | "workflow.step.confirm"
            | "workflow.step.approve"
            | "workflow.step.human_review"
            | "orchestration.input"
            | "domain.trust.add"
            | "domain.trust.remove"
            | "domain.install"
            | "domain.activate"
            | "domain.deactivate"
            | "domain.uninstall"
            | "proposal.adopt"
            | "proposal.reject"
            | "experience.restore" => action,
            _ if devdesk_core::rpc_contracts::contract(action).is_some() => action,
            _ => "rpc",
        };
        directory.append(json!({
            "action":action,"result":result,"subject_id":principal.map(|p|&p.subject),
            "source":principal.map(|p|p.source),"grant":principal.and_then(|p|p.grant.as_ref()),
            "membership":principal.and_then(|p|p.membership.as_ref()),"command_hash":request.map(configuration_hash)
        }))
    }
    pub(crate) fn check_peer_assignment(&self, actor: &Value) -> Result<()> {
        let directory = self.directory.as_ref().ok_or_else(denied)?;
        // A request may already hold an admission lock in this thread.
        // Never attempt a policy replacement from inside a channel operation.
        let latest = Policy::read(&directory.path, self)?;
        let active = directory
            .policy
            .try_read()
            .map_err(|_| err("session_busy", "目录更新中"))?;
        if latest.revision < active.revision
            || (latest.revision == active.revision && active.digest != latest.digest)
        {
            return Err(invalid());
        }
        let matches = |policy: &Policy| {
            policy.subjects.iter().any(|entry| {
                actor["subject_id"] == entry.subject_id
                    && actor["grant"] == json!(entry.grant)
                    && actor["membership"] == json!(entry.membership)
                    && entry
                        .grant
                        .effective(entry.membership.as_ref(), "conversation.send", now())
            })
        };
        if matches(&active) && matches(&latest) {
            Ok(())
        } else {
            Err(denied())
        }
    }
    pub(crate) fn self_access(&self, lease: &Lease) -> Result<Value> {
        let policy = self.policy()?;
        let member = &lease.principal;
        if !lease.valid() || policy.as_ref().is_some_and(|p| !p.permits(member)) {
            return Err(denied());
        }
        let time = now();
        let actions = member.grant.as_ref().map(|grant| {
            devdesk_core::rpc_contracts::kernel_inventory()
                .keys()
                .filter(|method| grant.effective(member.membership.as_ref(), method, time))
                .collect::<Vec<_>>()
        });
        Ok(
            json!({"subject_id":member.subject, "source":member.source, "grant":member.grant,
            "membership":member.membership, "operator":member.operator, "actions":actions}),
        )
    }
    pub(crate) fn audit_page(&self, lease: &Lease, offset: usize) -> Result<Value> {
        let directory = self.directory.as_ref().ok_or_else(denied)?;
        let _policy = directory.current(self)?;
        if !lease.valid() {
            return Err(denied());
        }
        let project = match &lease.principal.grant {
            Some(grant) if grant.role == ProjectRole::Auditor => Some(&grant.project_id),
            None if lease.principal.operator => None,
            _ => return Err(denied()),
        };
        let mut file = directory.journal.lock().map_err(|_| invalid())?;
        file.rewind().map_err(storage)?;
        let mut rows = Vec::new();
        let mut visible = 0;
        let mut grants = BTreeMap::new();
        for line in BufReader::new(&mut *file).lines() {
            let mut row: Value =
                serde_json::from_str(&line.map_err(storage)?).map_err(|_| invalid())?;
            if let Some(id) = project {
                // A project sees only its own changes. Even unrelated file revisions,
                // credential fingerprints and the global roster must remain private.
                if row["action"] == "identity.policy" {
                    let next = row["grants"]
                        .as_array()
                        .ok_or_else(invalid)?
                        .iter()
                        .filter(|entry| entry["grant"]["project_id"] == *id)
                        .map(|entry| {
                            let subject = entry["subject_id"].as_str().ok_or_else(invalid)?;
                            let mut grant = entry["grant"].clone();
                            let key = if let Some(post) = entry["membership"]["id"].as_str() {
                                grant["membership"] = entry["membership"].clone();
                                format!("{subject}/{post}")
                            } else {
                                subject.to_owned()
                            };
                            Ok((key, grant))
                        })
                        .collect::<Result<BTreeMap<_, _>>>()?;
                    if next == grants {
                        continue;
                    }
                    row = json!({"action":"identity.policy", "result":"accepted",
                        "event_id":row["event_id"],"time":row["time"],"grant":{"project_id":id},
                        "previous_grants":grants,"grants":next});
                    grants = next;
                } else if row["grant"]["project_id"] != *id {
                    continue;
                }
            }
            visible += 1;
            if visible > offset {
                rows.push(row);
            }
            if rows.len() == 100 {
                return Ok(json!({"items":rows,"next_offset":visible}));
            }
        }
        Ok(json!({"items":rows,"next_offset":null}))
    }
}

#[cfg(test)]
#[path = "principal_tests.rs"]
mod tests;
