//! 领域对象的写入：单个对象由 `domain.entity.put` 提交，服务办结时的几个对象作为一次提交。
//! 两条路径使用同一份类型规则。
use super::*;
use devdesk_adapters::domain_packages::CheckedEntity;
use devdesk_core::{EntityBatch, EntityWrite};

/// 类型规则写进命令，由内核在提交时核对。
pub(super) fn payload(
    reference: &str,
    data: &Value,
    relations: Value,
    checked: &CheckedEntity<'_>,
) -> Value {
    let schema = checked.schema;
    let mut payload = json!({
        "type_ref":reference, "data":data, "relations":relations,
        "index":checked.index, "artifact_fields":checked.artifact_fields,
    });
    if let Some(lifecycle) = schema.get("x-devdesk-lifecycle") {
        payload["lifecycle"] = lifecycle.clone();
    }
    if let Some(field) = schema.get("x-devdesk-material-list") {
        payload["material_list"] = field.clone();
    }
    if schema["x-devdesk-delegated-origin"] == true {
        // Only the receiver's trusted hand-off path may supply this origin.
        payload["public_origin"] = Value::Bool(true);
    }
    payload
}

/// A confirmation that authorizes a delegation wakes the workflow that waits for it.
pub(super) fn announce(engine: &devdesk_core::Engine, id: &str, data: &Value) {
    if data["kind"] == "workflow.delegation.authorization"
        && let Some(root) = data["root"].as_str().filter(|s| !s.trim().is_empty())
    {
        delegation::emit_delegation_wakeup_event(
            engine,
            root,
            &format!("authorized:{id}"),
            json!({
                "kind": "delegation.authorized",
                "confirmation": id,
                "destination": data["destination"],
                "environment": data["environment"],
                "scope": data["scope"],
            }),
        );
    }
}

/// 一次提交里的一个对象。
pub(crate) struct Row<'a> {
    pub id: String,
    pub type_ref: &'a str,
    pub data: &'a Value,
    pub expected: u64,
}

/// 一次提交的身份：命令编号和内容摘要。同一编号重复提交返回原结果。
pub(crate) struct Commit<'a> {
    pub command: &'a str,
    pub content: &'a str,
}

/// 每一行的核对与 `domain.entity.put` 相同，全部通过后在项目库的一个事务里写入。
pub(crate) fn put_all(
    workspace: &Workspace,
    (project, epoch): (&str, u64),
    commit: &Commit<'_>,
    rows: &[Row<'_>],
    origin: workspace::RequestOrigin<'_>,
) -> devdesk_domain::Result<EntityBatch> {
    workspace.require_listed_project(project)?;
    let packages = workspace.domain_packages()?;
    let named: Vec<_> = rows.iter().map(|row| (row.type_ref, row.data)).collect();
    packages.validate_entities(project, epoch, &named, |digest, checked| {
        packages.require_project_admission(project, true)?;
        let writes: Vec<_> = rows
            .iter()
            .zip(&checked)
            .map(|(row, checked)| EntityWrite {
                digest: digest.into(),
                relations: checked.relations.clone(),
                command: Command {
                    command_id: commit.command.into(),
                    target: Some(row.id.clone()),
                    expected_revision: Some(row.expected),
                    payload: payload(row.type_ref, row.data, json!({}), checked),
                },
            })
            .collect();
        let engine = workspace.project_engine(Some(project))?;
        let written = engine.write_domain_entities(
            commit.command,
            commit.content,
            &writes,
            &origin.context(Some(project.into()))?,
        )?;
        if matches!(written, EntityBatch::Written(_)) {
            for row in rows {
                announce(&engine, &row.id, row.data);
            }
        }
        Ok(written)
    })
}
