//! A signature remains an immutable historical receipt. A separate, permanent
//! withdrawal record invalidates its future use, including by frozen old plans.
use super::*;
use std::sync::{Mutex, MutexGuard};

const LOCKS: usize = 128;
static RELEASES: [Mutex<()>; LOCKS] = [const { Mutex::new(()) }; LOCKS];

// Workspace processes exclusively own their dataset. Serialize the external
// package effect and the corresponding withdrawal within that same Host.
// Commands committing through the workflow ledger use the version-0 witness.
pub(crate) fn guard(root: &str) -> Result<MutexGuard<'static, ()>> {
    let slot = root
        .bytes()
        .fold(0usize, |n, b| n.wrapping_mul(31).wrapping_add(b as usize))
        % LOCKS;
    RELEASES[slot]
        .lock()
        .map_err(|_| err("storage", "发布执行锁不可用"))
}

fn key(id: &str) -> String {
    format!("withdraw:{id}")
}

pub(super) fn withdrawal(engine: &Engine, id: &str) -> Result<Option<Value>> {
    Ok(engine
        .store
        .extension_state_get(NS, &key(id))?
        .map(|r| r.value))
}

pub(super) fn active(engine: &Engine, id: &str) -> Result<ResourceVersion> {
    if withdrawal(engine, id)?.is_some() {
        return Err(err(
            "decision_withdrawn",
            "签署已撤回。请重新提出修订并签署，已生效的发布请单独核对和回退",
        ));
    }
    Ok(ResourceVersion {
        resource: ResourceKey::extension_state(NS, &key(id)),
        revision: 0,
    })
}

pub(super) fn check_job(engine: &Engine, job: &Value) -> Result<()> {
    let ids = job["approvals"]
        .as_array()
        .filter(|r| r.len() == 3)
        .ok_or_else(|| err("storage", "发布任务缺少三次签署"))?;
    for id in ids {
        active(
            engine,
            id.as_str()
                .ok_or_else(|| err("storage", "发布任务缺少签署凭证"))?,
        )?;
    }
    Ok(())
}

// All job keys use a hex digest. Partition a full page to keep old pilot
// releases visible to the revocation path, even in long-lived projects.
pub(super) fn jobs(engine: &Engine) -> Result<Vec<ExtensionRecord>> {
    let mut pending = vec!["job:".to_string()];
    let mut out = Vec::new();
    while let Some(prefix) = pending.pop() {
        let batch = engine.store.extension_state_list(NS, Some(&prefix), 500)?;
        if batch.len() == 500 && prefix.len() < 68 {
            pending.extend(
                "0123456789abcdef"
                    .chars()
                    .rev()
                    .map(|c| format!("{prefix}{c}")),
            );
        } else {
            out.extend(batch);
        }
    }
    Ok(out)
}

pub(crate) fn withdraw(
    workspace: &Workspace,
    p: &Value,
    origin: workspace::RequestOrigin<'_>,
) -> Result<Value> {
    let project = text(p, "project_id")?;
    let root = text(p, "root")?;
    let command = text(p, "command_id")?;
    let id = text(p, "confirmation_id")?;
    let output = text(p, "output")?;
    let reason = text(p, "reason")?.trim();
    require(
        uuid::Uuid::parse_str(root).is_ok()
            && command.len() <= 256
            && id.len() <= 256
            && output.len() <= 256
            && reason.chars().count() <= 2048,
        "撤回决定参数无效",
    )?;
    let context = origin.context(Some(project.into()))?;
    let operator = context
        .operator_identity()
        .filter(|_| context.can_sign_human_decision())
        .ok_or_else(|| err("permission_denied", "撤回须由有签署权限的工作台操作员提交"))?;
    let engine = workspace.project_engine(Some(project))?;
    let command_id = format!("withdraw:{command}");
    let fingerprint =
        configuration_hash(&(project, root, id, output, reason, &operator.subject_id));
    if let Some(receipt) = engine.store.replay_commit(&command_id, &fingerprint)? {
        return Ok(receipt.result);
    }
    let h = WorkflowHeaderFacts::read(&engine, root)?;
    let step = h
        .instance
        .steps
        .iter()
        .find(|s| s.outputs.get("result").is_some_and(|r| r == output))
        .ok_or_else(|| err("invalid_params", "找不到同一事项的原签署对象"))?;
    let tag = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| {
            s.key == step.step
                && s.confirmation == devdesk_domain::ConfirmationPolicy::Human
                && !s.allow_completion_override
        })
        .and_then(|s| {
            s.tags
                .iter()
                .find_map(|t| t.strip_prefix("required-decision:"))
        })
        .filter(|t| matches!(*t, "definition" | "requirements" | "acceptance" | "release"))
        .ok_or_else(|| {
            err(
                "invalid_params",
                "只有领域定义、需求、验收和上线签署允许撤回",
            )
        })?;
    let (witness, confirmation) = confirmation(&engine, step)?;
    let proof = confirmation
        .filter(|r| r["id"] == id)
        .ok_or_else(|| err("invalid_params", "请核对同一事项、签署编号和输出版本"))?;
    require(
        operator.grant.is_none() || proof["data"]["operator"]["subject_id"] == operator.subject_id,
        "仅原签署人或主工作台操作员可撤回",
    )?;
    let valid = active(&engine, id)?;
    let resource = valid.resource.clone();
    let mut reads = vec![
        valid,
        witness,
        devdesk_core::extension_runtime::version(&h.header),
    ];
    let mut affected = vec![];
    for row in jobs(&engine)? {
        let job = &row.value;
        if job["root"] != root
            || !job["approvals"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == id))
        {
            continue;
        }
        require(
            job["state"] != "handed_over",
            "已交接版本请核对运行情况并单独回退",
        )?;
        // Closing the pilot drains admitted writes before the withdrawal
        // commits. A failed commit can be retried. A fresh tick will reopen
        // an unchanged, still approved pilot.
        if job["epoch"].is_u64()
            && !matches!(job["state"].as_str(), Some("rolling_back" | "rolled_back"))
        {
            workspace
                .domain_packages()?
                .suspend_release(text(&job["candidate"], "domain")?, text(job, "release_id")?)?;
        }
        reads.push(ResourceVersion {
            resource: ResourceKey::extension_state(NS, &row.key),
            revision: row.revision,
        });
        affected.push(
            json!({"release_id":job["release_id"],"state":job["state"],"epoch":job["epoch"]}),
        );
    }
    let receipt = json!({"withdrawn":true,"root":root,"kind":tag,"confirmation_id":id,"output":output,
        "command_id":command,"subject":operator.subject_id,"reason":reason,"withdrawn_at":now(),"affected":affected});
    engine.store.commit_changes(&PreparedChangeSet {
        command_id,
        fingerprint,
        read_set: ReadSet::new(reads)?,
        changes: vec![ResourceChange {
            resource,
            value: json!({"value":receipt}),
        }],
        result: receipt.clone(),
        time: now() as i64,
    })?;
    Ok(receipt)
}
