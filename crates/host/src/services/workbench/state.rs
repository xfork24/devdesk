//! 随办结提交的业务状态：授权与 `state_put` 相同，所有写入在项目库里是一次提交。
use super::*;
use crate::domains::entity_write::{Commit, Row, put_all};
use devdesk_core::{EntityBatch, service_runtime::completion::Write};

/// 提交编号以外，再用内容摘要确认重放的是同一份写入。
pub(crate) fn content(effect: &Value) -> String {
    super::super::hash(&("service-completion", &effect["state"]))
}

/// 这次提交是否已经生效。只查项目库的回执，不看当前的包和授权。
pub(crate) fn written(
    app: &App,
    project: &str,
    command: &str,
    effect: &Value,
) -> Result<Option<Vec<u64>>> {
    app.workspace()?
        .project_engine(Some(project))?
        .domain_entities_written(command, &content(effect))
}

/// 写入全部状态，或一项都不写。
pub(crate) fn commit(
    app: &App,
    project: &str,
    request: &Value,
    (command, effect): (&str, &Value),
    writes: &[Write<'_>],
) -> Result<EntityBatch> {
    let w = app.workspace()?;
    let bound = Bound::to(&w, project, request)?;
    let pilot = crate::services::release::state_pilot(
        &w,
        request,
        &bound.domain,
        bound.epoch,
        &bound.digest,
    )?;
    w.domain_packages()?
        .require_project_admission(project, pilot)?;
    let rows = writes
        .iter()
        .map(|write| {
            let op = operation(&bound.catalog, request, write.operation)?;
            if op["effect"] != "state_put" || op["target"] != "domain.entity.put" {
                return Err(denied());
            }
            let (_, id) = state_entity(&bound.domain, request, &json!({"key":write.key}))?;
            Ok(Row {
                id,
                type_ref: text(&op["fixed"], "type_ref")?,
                data: write.data,
                expected: write.expected,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    put_all(
        &w,
        (project, bound.epoch),
        &Commit {
            command,
            content: &content(effect),
        },
        &rows,
        RequestOrigin::DomainFrame(&bound.domain),
    )
}
