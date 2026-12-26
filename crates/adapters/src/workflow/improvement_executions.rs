//! Project-scoped, read-only RSI projection. Page by root, never by finding.request_id:
//! re-diagnosis replaces that pointer, but not the earlier request or its receipt.
use super::*;
use rusqlite::OptionalExtension;

pub(crate) const COUNTS: &str = concat!(
    r#"SELECT
 (SELECT count(*) FROM governance_records i WHERE i.type='workflow_instance'
  AND i.owner_project=?1 AND i.data->>'$.root_instance_id'=i.id
  AND i.data->>'$.parent_execution_id' IS NULL AND "#,
    evaluation!(),
    r#"),
 count(*) FILTER(WHERE data->>'$.status' IN ('classified','undiagnosed')),
 count(*) FILTER(WHERE data->>'$.status'='repairing'),
 count(*) FILTER(WHERE data->>'$.status'='closed')
 FROM governance_records WHERE type='improvement_finding' AND owner_project=?1"#
);

// Only unambiguous same-project sources are linked. Source evidence can live in a
// completed work pack. The projection has the same ids as the active tables.
pub(crate) const EXECUTIONS: &str = concat!(
    r#"
 WITH roots AS (
 SELECT i.id AS root,i.created_at AS started,i.name AS title,i.data->>'$.status' AS state,
  r.id AS request_id,r.data->>'$.status' AS request_status,r.data->>'$.policy_id' AS policy,
  r.data->>'$.reason_code' AS reason_code,substr(r.data->>'$.reason',1,350) AS reason,
  r.data->>'$.diagnosis.judgement.category' AS category,
  r.data->>'$.policy.proposer_ref' AS proposer,
  substr(r.data->>'$.diagnosis.judgement.cause',1,100) AS summary,
  r.data->>'$.origin.bundle.evidence[0].record' AS evidence,
  coalesce(r.data->>'$.allocation_scope.origin_root',r.data->>'$.origin.instance_id') AS origin,
  f.id AS finding,f.data->>'$.status' AS current_status,
  f.data->>'$.place' AS place,f.data->>'$.signal' AS signal,
  substr(f.data->>'$.form',1,128) AS form,f.data->>'$.count' AS occurrences,
  (SELECT j.value FROM json_each(r.data,'$.allocations') j WHERE j.value->>'$.root_instance_id'=i.id LIMIT 1) AS allocation
 FROM governance_records i
 LEFT JOIN governance_records r ON r.id=i.refs->>'$.improvement_evaluation'
    AND r.type='workflow_improvement_request' AND r.owner_project=?1
 LEFT JOIN governance_records f ON f.id=r.data->>'$.cause_id'
    AND f.type='improvement_finding' AND f.owner_project=?1
 WHERE i.type='workflow_instance' AND i.owner_project=?1 AND i.data->>'$.root_instance_id'=i.id
   AND i.data->>'$.parent_execution_id' IS NULL AND "#,
    evaluation!(),
    r#"
 ), ranked AS (
 SELECT *,CASE WHEN policy='finding-diagnosis' THEN 'diagnosis'
   ELSE coalesce(replace(allocation->>'$.phase','_execution_id',''),'evaluation') END AS phase,
 CASE WHEN policy='finding-diagnosis' THEN coalesce(reason_code,request_status,'unknown')
   ELSE coalesce(allocation->>'$.outcome',state) END AS result,
 row_number() OVER(PARTITION BY finding,policy ORDER BY started,root) AS attempt,
 lead(root) OVER(PARTITION BY finding,policy ORDER BY started,root) AS successor
 FROM roots
 ), linked AS (
 SELECT x.*, w.data->>'$.root_instance_id' AS origin_root
 FROM ranked x
 LEFT JOIN governance_records e ON e.id=x.evidence AND e.owner_project=?1
   AND e.type IN ('workflow_decision','controller_tool_call','platform_call','workflow_execution_history')
 LEFT JOIN governance_records c ON e.type='controller_tool_call' AND c.id=e.definition_id
   AND c.type='workflow_controller' AND c.owner_project=?1
 LEFT JOIN governance_records w ON w.id=coalesce(x.origin,c.data->>'$.root_instance_id',e.data->>'$.instance_id',
   e.data->>'$.preflight.binding.instance_id',e.data->>'$.workflow_instance_id')
   AND w.type='workflow_instance' AND w.owner_project=?1
 WHERE (?2 IS NULL OR root=?2) AND (?3 IS NULL OR finding=?3)
   AND (?4 IS NULL OR phase=?4) AND (?5 IS NULL OR result=?5)
 )
 SELECT json_object('work_kind','improvement','root_instance_id',root,'created_at',started,
    'title',title,'status',state,'improvement_request_id',request_id,'improvement_kind',phase,
    'request_status',request_status,'result_status',result,'reason',reason,'category',category,'summary',summary,
    'finding_id',finding,'finding_status',current_status,'place',place,'signal',signal,'form',form,
    'occurrences',occurrences,'agent_ref',proposer,'origin_root_id',origin_root,
    'origin_owner_id',o.definition_id,'origin_title',o.name,
    'attempt',CASE WHEN finding IS NOT NULL THEN attempt END,
    'successor',CASE WHEN finding IS NOT NULL THEN successor END,
    'tokens',CASE WHEN allocation->>'$.usage.unknown_usage_turns'=0 THEN allocation->>'$.usage.known_tokens' END,
    'finished_at',allocation->>'$.settled_at')
 FROM linked LEFT JOIN governance_records o ON o.id=origin_root AND o.type='workflow_instance' AND o.owner_project=?1
 WHERE (?6 IS NULL OR origin_root=?6)
 ORDER BY started DESC,root DESC LIMIT ?7 OFFSET ?8"#
);

pub(crate) fn read(conn: &Connection, project: &str, p: &Value) -> Result<Value> {
    let detail = p["view"] == "execution";
    let counts = if detail {
        Value::Null
    } else {
        conn.prepare_cached(COUNTS)
            .map_err(storage)?
            .query_row([project], |r| {
                Ok(json!({
                    "executions":r.get::<_,u64>(0)?,"waiting":r.get::<_,u64>(1)?,
                    "repairing":r.get::<_,u64>(2)?,"closed":r.get::<_,u64>(3)?
                }))
            })
            .map_err(storage)?
    };
    if p["view"] == "work_counts" {
        return Ok(counts);
    }
    for key in [
        "root_instance_id",
        "finding_id",
        "improvement_kind",
        "result_status",
        "origin_root_id",
    ] {
        require(
            p[key].is_null()
                || p[key]
                    .as_str()
                    .is_some_and(|v| !v.is_empty() && v.len() <= 512),
            "无效的改进筛选条件",
        )?;
    }
    let root = p["root_instance_id"].as_str();
    require(detail == root.is_some(), "改进执行详情需要根工作编号")?;
    let (offset, limit) = page_size(p)?;
    let cursor: u64 = conn
        .query_row("SELECT coalesce(max(id),0) FROM events", [], |r| r.get(0))
        .map_err(storage)?;
    if !p["snapshot"].is_null() && p["snapshot"] != cursor {
        return Err(err("revision_conflict", "执行列表已更新，请返回首页重读"));
    }
    let mut items = conn
        .prepare_cached(EXECUTIONS)
        .map_err(storage)?
        .query_map(
            params![
                project,
                root,
                p["finding_id"].as_str(),
                p["improvement_kind"].as_str(),
                p["result_status"].as_str(),
                p["origin_root_id"].as_str(),
                limit + 1,
                offset
            ],
            |r| r.get::<_, String>(0),
        )
        .map_err(storage)?
        .map(|v| serde_json::from_str(&v.map_err(storage)?).map_err(storage))
        .collect::<Result<Vec<Value>>>()?;
    if let Some(id) = root {
        let mut item = items
            .pop()
            .ok_or_else(|| err("not_found", "当前项目没有这次改进执行"))?;
        let mut steps = rows(conn, STEPS, project, id)?;
        item["truncated"] = json!(steps.len() > MAX_ROWS);
        steps.truncate(MAX_ROWS);
        // Read the frozen adapter label, never the credential or permission binding.
        let mut runtime = conn.prepare_cached(
            "SELECT runtime_binding->>'$.installation.key.provider' FROM sessions WHERE id=?1 AND project_id=?2"
        ).map_err(storage)?;
        for step in &mut steps {
            if let Some(session) = step["session_id"].as_str() {
                let provider = runtime
                    .query_row([session, project], |r| r.get::<_, Option<String>>(0))
                    .optional()
                    .map_err(storage)?;
                step["harness"] = json!(provider.flatten());
            }
        }
        item["steps"] = json!(steps);
        return Ok(item);
    }
    let more = items.len() > limit as usize;
    items.truncate(limit as usize);
    Ok(
        json!({"items":items,"counts":counts,"next_offset":more.then_some(offset+limit),"snapshot":cursor}),
    )
}
