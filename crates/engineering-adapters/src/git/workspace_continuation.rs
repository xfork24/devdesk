//! A native writer may continue only the exact quiescent work recorded by the
//! kernel for that execution, frozen input and permission scope. A stopped
//! author needs a kernel-verified checkpoint to hand its work to a successor.
use super::*;
use rusqlite::{OpenFlags, OptionalExtension};
use std::{collections::BTreeSet, io::Read};

impl CliGit {
    pub(super) fn pending_work_state(
        &self,
        c: &RepositoryContext,
        revision: &str,
    ) -> Result<Value> {
        let repo = self.context(c)?;
        let path = Path::new(&c.source.worktree);
        self.verify_worktree(&repo, path, &c.source.branch)?;
        require(
            self.oid(path, "HEAD")? == revision,
            "工作树已偏离原冻结版本",
        )?;
        require(
            self.output(path, &["ls-files", "--unmerged"])?.is_empty(),
            "工作树仍有未解决的合并冲突",
        )?;
        let mut names = BTreeSet::new();
        for args in [
            vec!["diff", "--name-only", "--no-renames", "-z", "HEAD", "--"],
            vec![
                "diff",
                "--cached",
                "--name-only",
                "--no-renames",
                "-z",
                "HEAD",
                "--",
            ],
            vec!["ls-files", "--others", "--exclude-standard", "-z"],
        ] {
            let output = self.git(path, &args, None)?;
            require(output.code == 0, "工作树文件清单读取失败")?;
            for bytes in output.stdout.split(|b| *b == 0).filter(|b| !b.is_empty()) {
                let name = std::str::from_utf8(bytes).map_err(storage)?;
                require(
                    Path::new(name)
                        .components()
                        .all(|p| matches!(p, std::path::Component::Normal(_))),
                    "工作树文件越界",
                )?;
                names.insert(name.to_owned());
            }
        }
        let mut files = Vec::new();
        for name in names {
            let mut full = path.to_path_buf();
            for part in Path::new(&name).components() {
                full.push(part);
                if full.exists() || full.is_symlink() {
                    reject_symlink(&full)?;
                }
            }
            let metadata = match fs::symlink_metadata(&full) {
                Ok(meta) => meta,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    files.push(json!({"path":name,"kind":"deleted"}));
                    continue;
                }
                Err(e) => return Err(storage(e)),
            };
            require(metadata.is_file(), "未封存内容不是普通文件，保留现场待核对")?;
            let mut hash = Sha256::new();
            let mut file = File::open(&full).map_err(storage)?;
            let mut buffer = [0u8; 65536];
            let mut read = 0u64;
            loop {
                let n = file.read(&mut buffer).map_err(storage)?;
                if n == 0 {
                    break;
                }
                read += n as u64;
                require(read <= metadata.len(), "核对期间文件仍在增长，保留现场")?;
                hash.update(&buffer[..n]);
            }
            require(read == metadata.len(), "核对期间文件长度已变化，保留现场")?;
            #[cfg(unix)]
            let executable = {
                use std::os::unix::fs::PermissionsExt;
                metadata.permissions().mode() & 0o111 != 0
            };
            #[cfg(not(unix))]
            let executable = false;
            files.push(json!({"path":name,"kind":"file","bytes":metadata.len(),"executable":executable,"sha256":format!("{:x}",hash.finalize())}));
        }
        let index = self.git(
            path,
            &[
                "diff",
                "--cached",
                "--binary",
                "--full-index",
                "--no-ext-diff",
                "--no-textconv",
                "HEAD",
                "--",
            ],
            None,
        )?;
        require(index.code == 0, "原暂存区无法核对")?;
        Ok(
            json!({"revision":revision,"files":files,"index_sha256":format!("{:x}",Sha256::digest(&index.stdout))}),
        )
    }

    pub(super) fn native_workspace_continuation(
        &self,
        c: &RepositoryContext,
        revision: &str,
    ) -> Result<bool> {
        let database = self.project(&c.project)?.join("project.sqlite3");
        if !database.is_file() {
            return Ok(false);
        }
        let conn = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(storage)?;
        conn.busy_timeout(Duration::from_secs(5)).map_err(storage)?;
        // The core has already reserved a unique writer and frozen its original
        // startup request. Merely having an old Session is not admission.
        let mut q = conn.prepare("SELECT o.data FROM governance_records o JOIN turns t ON t.id=o.definition_id AND t.status='dispatching' JOIN executions e ON e.id=json_extract(o.data,'$.execution_id') AND e.writer_revoked=0 AND e.status='prepared' WHERE o.type='conversation_open_intent' AND json_extract(o.data,'$.status')='prepared' AND coalesce(json_extract(o.data,'$.request.workspace.handle.source.payload.context.source.worktree'),json_extract(o.data,'$.request.code_view.context.source.worktree'))=?1 LIMIT 2").map_err(storage)?;
        let requests = q
            .query_map([&c.source.worktree], |r| r.get::<_, String>(0))
            .map_err(storage)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?;
        if requests.len() != 1 {
            return Ok(false);
        }
        let pending: Value = serde_json::from_str(&requests[0]).map_err(storage)?;
        let request = &pending["request"];
        let view = json!({"context":c,"revision":revision});
        let original_view = if request["workspace"].is_object() {
            if request["workspace"]["exclusive_write"] != true
                || request["workspace"]["operation_id"] != pending["worker_operation_id"]
                || request["workspace"]["session_id"] != pending["session_id"]
            {
                return Ok(false);
            }
            &request["workspace"]["handle"]["source"]["payload"]
        } else {
            &request["code_view"]
        };
        let authority = &pending["authority"]["workflow"];
        let scope = &request["session"]["runtime_binding"]["permissions"]["scope"];
        if !scope.is_object()
            || *original_view != view
            || !authority.is_object()
            || request["session"]["id"] != pending["session_id"]
            || request["session"]["id"] != authority["session_id"]
            || request["configured_task"]["source"]["execution_id"] != authority["execution_id"]
            || request["execution"]["operation_id"] != pending["worker_operation_id"]
        {
            return Ok(false);
        }
        let session = pending["session_id"].as_str().unwrap_or("");
        let same_session: Option<String> = conn.query_row(
            "SELECT w.data FROM governance_records w JOIN turns t ON t.id=json_extract(w.data,'$.turn_id') AND t.status='completed' WHERE w.type='workspace_continuation_checkpoint' AND w.immutable=1 AND w.definition_id=?1 ORDER BY w.rowid DESC LIMIT 1",
            [session], |r| r.get(0),
        ).optional().map_err(storage)?;
        let (saved, copied_from) = if same_session.is_some() {
            (same_session, None)
        } else if let Some(previous) = request["session"]["predecessor"].as_str() {
            let saved = conn.query_row(
                "SELECT w.data FROM governance_records handoff
                 JOIN governance_records proof ON proof.id=json_extract(handoff.data,'$.recovery_proof')
                 JOIN governance_records w ON w.id=json_extract(handoff.data,'$.checkpoint_id')
                 JOIN turns t ON t.id=json_extract(w.data,'$.turn_id') AND t.status='cancelled'
                 WHERE handoff.id='workspace-output-repair-successor:'||?1 AND handoff.definition_id=?1
                   AND handoff.type='workspace_output_repair_successor' AND handoff.immutable=1
                   AND json_extract(handoff.data,'$.previous_session_id')=?2
                   AND proof.type='workflow_agent_output_repair' AND proof.immutable=1
                   AND json_extract(proof.data,'$.available')=1
                   AND json_extract(proof.data,'$.checkpoint_id')=w.id
                   AND proof.scope=handoff.scope AND w.scope=handoff.scope
                   AND w.type='workspace_continuation_checkpoint' AND w.immutable=1 AND w.definition_id=?2
                   AND t.session_id=?2",
                rusqlite::params![session, previous], |r| r.get(0),
            ).optional().map_err(storage)?;
            (saved, Some(previous))
        } else {
            (None, None)
        };
        let mut amendment = Value::Null;
        let (saved, retried_execution) = if let Some(saved) = saved {
            (Some(saved), None)
        } else {
            let execution = authority["execution_id"].as_str().unwrap_or("");
            let retry = conn.query_row(
                "SELECT w.data,h.definition_id,json_extract(handoff.data,'$.amendment') FROM governance_records handoff
                 JOIN governance_records w ON w.id=json_extract(handoff.data,'$.checkpoint_id')
                 JOIN governance_records h ON h.definition_id=json_extract(handoff.data,'$.previous_execution_id')
                   AND h.type='workflow_execution_history' AND h.immutable=1
                   AND json_extract(h.data,'$.failure.code')='agent_interrupted_retryable'
                   AND json_extract(h.data,'$.failure.source_ref')=w.id
                 JOIN turns t ON t.id=json_extract(w.data,'$.turn_id') AND t.session_id=w.definition_id
                   AND t.status IN ('cancelled','failed','completed')
                 WHERE handoff.id='workflow-retry-workspace:'||?1 AND handoff.definition_id=?1
                   AND handoff.type='workflow_retry_workspace' AND handoff.immutable=1
                   AND w.type='workspace_continuation_checkpoint' AND w.immutable=1
                   AND w.owner_project=?2 AND h.owner_project=?2 AND handoff.owner_project=?2",
                rusqlite::params![execution, c.project], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?, r.get::<_,Option<String>>(2)?)),
            ).optional().map_err(storage)?;
            match retry {
                Some((saved, old, amended)) => {
                    amendment = amended
                        .map(|text| serde_json::from_str(&text).map_err(storage))
                        .transpose()?
                        .unwrap_or(Value::Null);
                    (Some(saved), Some(old))
                }
                None => {
                    let resumed = provider_wait_checkpoint(&conn, authority, &c.project)?;
                    (resumed, Some(execution.to_owned()))
                }
            }
        };
        let Some(saved) = saved else {
            return Ok(false);
        };
        let mut checkpoint: Value = serde_json::from_str(&saved).map_err(storage)?;
        if let Some(previous) = retried_execution {
            if checkpoint["authority"]["execution_id"] != previous
                || checkpoint["authority"]["session_id"] != checkpoint["session_id"]
            {
                return Ok(false);
            }
            checkpoint["authority"]["execution_id"] = authority["execution_id"].clone();
            checkpoint["authority"]["session_id"] = json!(session);
            let Some(executions) = checkpoint["authority"]["executions"].as_array_mut() else {
                return Ok(false);
            };
            let Some(execution) = executions
                .first_mut()
                .filter(|execution| **execution == previous)
            else {
                return Ok(false);
            };
            *execution = authority["execution_id"].clone();
            // A timeout extension or a runtime switch moves the kept work to exactly the
            // amended plan and contract.
            if !amendment.is_null() {
                if !matches!(
                    amendment["kind"].as_str(),
                    Some("timeout_extension" | "runtime_switch")
                ) || checkpoint["authority"]["plan_revision_id"]
                    != amendment["from_plan_revision_id"]
                    || checkpoint["authority"]["contract_digest"]
                        != amendment["from_contract_digest"]
                {
                    return Ok(false);
                }
                checkpoint["authority"]["plan_revision_id"] =
                    amendment["to_plan_revision_id"].clone();
                checkpoint["authority"]["contract_digest"] =
                    amendment["to_contract_digest"].clone();
            }
        }
        if let Some(previous) = copied_from {
            if checkpoint["session_id"] != previous
                || checkpoint["authority"]["session_id"] != previous
            {
                return Ok(false);
            }
            checkpoint["authority"]["session_id"] = json!(session);
        }
        if checkpoint["issuer"] != "kernel_workspace_checkpoint"
            || checkpoint["authority"] != *authority
            || checkpoint["view"] != view
            || checkpoint["authorization"] != *scope
            || checkpoint["agent_revision_id"] != request["session"]["agent"]
        {
            return Ok(false);
        }
        let state = self.pending_work_state(c, revision)?;
        if checkpoint["state"] != state {
            return Ok(false);
        }
        let within = |path: &str, parent: &str| {
            parent == "." || path == parent || path.starts_with(&format!("{parent}/"))
        };
        for file in state["files"].as_array().into_iter().flatten() {
            let name = file["path"].as_str().unwrap_or("");
            if !scope["writable_paths"].as_array().is_some_and(|paths| {
                paths
                    .iter()
                    .any(|p| p.as_str().is_some_and(|p| within(name, p)))
            }) || scope["read_only_paths"].as_array().is_some_and(|paths| {
                paths
                    .iter()
                    .any(|p| p.as_str().is_some_and(|p| within(name, p)))
            }) {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// What a step had written when its provider dropped it. The same execution goes on in a new
/// session, and names the files it may find there.
fn provider_wait_checkpoint(
    conn: &Connection,
    authority: &Value,
    project: &str,
) -> Result<Option<String>> {
    let execution = authority["execution_id"].as_str().unwrap_or("");
    let instance = authority["instances"][0].as_str().unwrap_or("");
    conn.query_row(
        "SELECT w.data FROM governance_records i JOIN json_each(i.data,'$.steps') s
         JOIN governance_records w ON w.id=json_extract(s.value,'$.provider_wait.checkpoint_id')
         JOIN turns t ON t.id=json_extract(w.data,'$.turn_id') AND t.session_id=w.definition_id
           AND t.status IN ('cancelled','failed')
         WHERE i.id=?1 AND i.type='workflow_instance' AND i.owner_project=?3
           AND json_extract(s.value,'$.id')=?2
           AND json_extract(s.value,'$.provider_wait.state')='resumed'
           AND w.type='workspace_continuation_checkpoint' AND w.immutable=1 AND w.owner_project=?3",
        rusqlite::params![instance, execution, project],
        |row| row.get(0),
    )
    .optional()
    .map_err(storage)
}
