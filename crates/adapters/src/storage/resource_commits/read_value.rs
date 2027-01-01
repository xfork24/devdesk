use super::*;

pub(super) fn value(conn: &Connection, key: &ResourceKey) -> Result<Option<Value>> {
    key.validate()?;
    match key.kind.as_str() {
        "extension_state" => {
            let (extension_id, state_key) = extension_state::identity(key)?;
            extension_state::get(conn, &extension_id, &state_key)?
                .map(serde_json::to_value)
                .transpose()
                .map_err(storage)
        }
        "extension_operation" | "extension_resource" | "extension_ops_runnable_page"
            | "extension_op_by_dedup" | "extension_project_summary" | "extension_resource_by_owner"
            | "extension_project_status" | "extension_operation_identity" | "extension_operation_page"
            | "extension_resource_page" | "extension_unprovisioned_owner_page" => extension_ledger::read(conn, key),
        // Exact immutable pack covering this work and workflow. An archived
        // governance row has no corresponding row on the writer connection.
        "work_archive" => {
            let (project,work,root):(String,String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            conn.cached_row(
                "SELECT a.digest FROM main.feature_archives a JOIN main.feature_cuts c
                 ON a.feature_id=c.feature_id AND a.digest=c.digest
                 WHERE a.project_id=?1 AND a.feature_id=?2 AND EXISTS
                 (SELECT 1 FROM json_each(a.roots) WHERE value=?3)",
                rusqlite::params![project,work,root], |r| r.get::<_,String>(0)
            ).optional().map_err(storage).map(|d|d.map(Value::String))
        }
        "selected_record"=>{
            let (kind,id,selected):(String,String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            require(kind!="selected_record","选择见证不能递归")?;
            Ok(value(conn,&ResourceKey::new(kind,id))?.filter(|v|v["id"]==selected))
        }
        // Collection tokens have no entity payload. Their version is maintained
        // by fact-table triggers and is read atomically with the selected facts.
        "collection" | "platform_call_namespace" => Ok(None),
        "catalog_clock" | "configuration_reset" => Ok(None),
        "event_entry"=>Ok(None),
        "workflow_step"|"workflow_step_replace"|"workflow_step_restore"|"workflow_step_delete"|"workflow_step_create"=>{
            let (instance,execution):(String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            conn.cached_row("SELECT s.value FROM governance_records i,json_each(i.data,'$.steps') s WHERE i.id=?1 AND i.type='workflow_instance' AND json_extract(s.value,'$.id')=?2",rusqlite::params![instance,execution],|r|r.get::<_,String>(0)).optional().map_err(storage)?.map(|s|serde_json::from_str(&s).map_err(storage)).transpose()
        }
        "workflow_header"=>conn.cached_row("SELECT json_remove(data,'$.steps') FROM governance_records WHERE id=?1 AND type='workflow_instance'",[&key.id],|r|r.get::<_,String>(0)).optional().map_err(storage)?.map(|s|serde_json::from_str(&s).map_err(storage)).transpose(),
        "workflow_execution_owner"=>{
            let mut q=conn.prepare_cached("SELECT json_extract(resource_id,'$[0]') FROM resource_versions WHERE kind='workflow_step_authority' AND json_extract(resource_id,'$[1]')=?1 LIMIT 2").map_err(storage)?;
            let ids=q.query_map([&key.id],|r|r.get::<_,String>(0)).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;
            require(ids.len()<=1,"步骤执行归属存在歧义")?;Ok(ids.first().map(|id|json!({"instance_id":id})))
        }
        "workflow_dispatch_source"=>{
            let (execution,plan):(String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_dispatch' AND definition_id=?1 AND json_extract(data,'$.plan_revision_id')=?2 ORDER BY rowid DESC LIMIT 1)",&[&execution,&plan])?.into_iter().next())
        }
        "permission_transition"=>{
            let (session,client):(String,Option<String>)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='permission_switch' AND definition_id=?1 AND ((?2 IS NULL AND json_extract(data,'$.status')!='adopted') OR (?2 IS NOT NULL AND json_extract(data,'$.status')='adopted' AND json_extract(data,'$.command.payload.client_message_id')=?2)) ORDER BY rowid DESC LIMIT 1)",&[&session,&client])?.into_iter().next())
        }
        "controller_latest_intent"=>{
            let (controller,epoch,method):(String,u64,String)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_intent' AND definition_id=?1 AND json_extract(data,'$.controller')=1 AND json_extract(data,'$.command.payload.controller_epoch')=?2 AND json_extract(data,'$.method')=?3 ORDER BY rowid DESC LIMIT 1)",&[&controller,&epoch,&method])?.into_iter().next())
        }
        "controller_user_inputs"=>{
            // The operator's own words to one manager after a point in time, newest last.
            let (controller,since):(String,u64)=serde_json::from_str(&key.id).map_err(storage)?;
            let mut rows=load_table_filtered_params::<Value>(conn,"governance_records","id IN (SELECT id FROM governance_records WHERE type='controller_input' AND definition_id=?1 AND created_at>?2 AND coalesce(json_extract(data,'$.message_source.kind'),'user')='user' ORDER BY rowid DESC LIMIT 8)",&[&controller,&(since as i64)])?;
            rows.sort_by_key(|row|row["created_at"].as_u64().unwrap_or(0));
            Ok(Some(json!(rows)))
        }
        "controller_pending_inputs"=>{
            let rows=load_table_filtered_params::<Value>(conn,"governance_records","id IN (SELECT id FROM governance_records WHERE type='controller_input' AND definition_id=?1 AND json_extract(data,'$.consumed')=0 ORDER BY rowid LIMIT 8)",&[&key.id])?;
            Ok(Some(json!(rows)))
        }
        "controller_delegation_reads" => {
            let (controller,turn):(String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            // Latest delivered detail per ticket. Return only reply IDs:
            // packed tool receipts must be restored by the project store.
            // Active controller waits use writer row IDs to validate this
            // witness at commit time.
            conn.cached_row(r#"
                WITH delivered AS (
                    SELECT json_extract(c.data,'$.arguments.delegation_id') AS ticket,
                           r.id AS reply, r.rowid AS seq
                    FROM main.governance_records c
                    JOIN main.governance_records r ON r.id='controller-tool-reply:'||c.id
                    WHERE c.type='controller_tool_call' AND c.definition_id=?1
                      AND json_extract(c.data,'$.turn_id')=?2
                      AND json_extract(c.data,'$.method')='query.workflow_delegation'
                      AND json_extract(c.data,'$.status')='succeeded'
                      AND json_type(c.data,'$.arguments.delegation_id')='text'
                      AND r.type='controller_tool_reply' AND r.definition_id=c.id
                      AND json_extract(r.data,'$.status')='delivered'
                ), latest AS (
                    SELECT ticket, max(seq) AS seq FROM delivered GROUP BY ticket ORDER BY seq DESC LIMIT 64
                )
                SELECT json_object('revision',coalesce(max(seq),0),
                    'items',json_group_array(json_object('id',ticket,'reply',reply) ORDER BY seq DESC, ticket))
                FROM latest JOIN delivered USING(ticket,seq)
            "#,rusqlite::params![controller,turn],|row|row.get::<_,String>(0))
            .map_err(storage).and_then(|s|serde_json::from_str(&s).map(Some).map_err(storage))
        }
        "controller_material_sources" => {
            let (controller,epoch,session):(String,u64,String)=serde_json::from_str(&key.id).map_err(storage)?;
            let mut q=conn.prepare_cached("SELECT c.id,source.value,coalesce(json_extract(c.data,'$.arguments.pointer'),'') FROM (SELECT id,data FROM governance_records WHERE type='controller_tool_call' AND definition_id=?1 AND json_extract(data,'$.epoch')=?2 AND json_extract(data,'$.session_id')=?3 AND json_extract(data,'$.method')='workflow.outputs.read' AND json_extract(data,'$.status')='succeeded' ORDER BY rowid DESC LIMIT 32) c,json_each(c.data,'$.arguments.ids') source LIMIT 128").map_err(storage)?;
            let rows=q.query_map(rusqlite::params![controller,epoch,session],|r|Ok(json!({"call_id":r.get::<_,String>(0)?,"source_id":r.get::<_,String>(1)?,"pointer":r.get::<_,String>(2)?}))).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;
            Ok(Some(json!(rows)))
        }
        "controller_execution_review" => {
            let (controller,epoch,instance,execution):(String,u64,String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records",r#"id=(
                SELECT id FROM governance_records WHERE type='controller_tool_call' AND definition_id=?1
                 AND json_extract(data,'$.epoch')=?2 AND json_extract(data,'$.method')='workflow.execution.inspect'
                 AND json_extract(data,'$.status')='succeeded'
                 AND coalesce(json_extract(data,'$.arguments.instance_id'),json_extract(data,'$.arguments.id'),?3)=?3
                 AND json_extract(data,'$.arguments.execution_id')=?4
                 ORDER BY rowid DESC LIMIT 1
            )"#,&[&controller,&epoch,&instance,&execution])?.into_iter().next())
        }
        "controller_inspection_receipt" => {
            let (controller, turn, request, projection): (String, String, String, String) =
                serde_json::from_str(&key.id).map_err(storage)?;
            conn.cached_row(r#"
                SELECT json_object('id',id) FROM governance_records
                WHERE type='controller_tool_call' AND definition_id=?1
                  AND json_extract(data,'$.turn_id')=?2
                  AND json_extract(data,'$.method')='workflow.inspect'
                  AND json_extract(data,'$.status')='succeeded'
                  AND json_extract(data,'$.inspection_basis.request')=?3
                  AND json_extract(data,'$.inspection_basis.projection')=?4
                ORDER BY rowid DESC LIMIT 1"#, rusqlite::params![controller,turn,request,projection],
                |r| r.get::<_,String>(0)
            ).optional().map_err(storage)?.map(|raw| serde_json::from_str(&raw).map_err(storage)).transpose()
        }
        "workflow_material_inputs" => Ok(Some(json!(load_table_filtered_params::<Value>(conn,"governance_records","id IN (SELECT id FROM governance_records WHERE type='workflow_material_input' AND definition_id=?1 ORDER BY rowid DESC LIMIT 64)",&[&key.id])?))),
        "workflow_step_decisions"=>{
            let rows=load_table_filtered_params::<Value>(conn,"governance_records","id IN (SELECT id FROM governance_records WHERE type='workflow_pending_decision' AND json_extract(data,'$.status')='pending' AND json_extract(data,'$.request.arguments.execution_id')=?1 ORDER BY rowid LIMIT 33)",&[&key.id])?;
            require(rows.len()<=32,"单个执行待决定项超过预算")?;Ok(Some(json!(rows)))
        }
        // Every request one plan revision still has, answered or not.
        "workflow_plan_decisions" => {
            let (instance, plan): (String, String) =
                serde_json::from_str(&key.id).map_err(storage)?;
            let rows = load_table_filtered_params::<Value>(
                conn,
                "governance_records",
                "id IN (SELECT id FROM governance_records WHERE type='workflow_pending_decision' AND definition_id=?1 AND json_extract(data,'$.plan_revision_id')=?2 AND json_extract(data,'$.status') IN ('pending','approved','rejected') AND json_extract(data,'$.confirmation_ref') IS NULL ORDER BY rowid)",
                &[&instance, &plan],
            )?;
            Ok(Some(json!(rows)))
        }
        // The first task an execution was given at or after a moment.
        "execution_task_after" => {
            let (execution, since): (String, i64) =
                serde_json::from_str(&key.id).map_err(storage)?;
            let id = conn
                .cached_row(
                    "SELECT id FROM governance_records WHERE type='configured_execution_task' AND created_at>=?2 AND json_extract(data,'$.source.execution_id')=?1 ORDER BY rowid LIMIT 1",
                    rusqlite::params![execution, since],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(storage)?;
            Ok(id.map(|id| json!({"id":id})))
        }
        // What a manager called before a moment, newest first.
        "controller_calls_before" => {
            let (controller, until): (String, i64) =
                serde_json::from_str(&key.id).map_err(storage)?;
            let mut query = conn.prepare_cached("SELECT json_object('at',created_at,'operation',json_extract(data,'$.method'),'status',json_extract(data,'$.status'),'error',json_extract(data,'$.error.code')) FROM governance_records WHERE type='controller_tool_call' AND definition_id=?1 AND created_at<=?2 ORDER BY rowid DESC LIMIT 24").map_err(storage)?;
            let rows = query
                .query_map(rusqlite::params![controller, until], |r| {
                    r.get::<_, String>(0)
                })
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?
                .into_iter()
                .map(|row| serde_json::from_str::<Value>(&row).map_err(storage))
                .collect::<Result<Vec<_>>>()?;
            Ok(Some(json!(rows)))
        }
        "workflow_step_rejected_decision" => Ok(load_table_filtered_params::<Value>(
            conn, "governance_records", r#"id=(
                SELECT id FROM governance_records WHERE type='workflow_pending_decision'
                AND json_extract(data,'$.status')='rejected'
                AND json_extract(data,'$.request.operation') IN ('workflow.step.confirm','workflow.step.accept')
                AND json_extract(data,'$.request.arguments.execution_id')=?1
                ORDER BY rowid DESC LIMIT 1
            )"#,&[&key.id])?.into_iter().next()),
        "controller_interaction_page" => {
            let mut notices = load_table_filtered_params::<Value>(
                conn,
                "governance_records",
                "id IN (SELECT id FROM governance_records WHERE type='controller_interaction' AND definition_id=?1 ORDER BY rowid DESC LIMIT 20)",
                &[&key.id],
            )?;
            for notice in &mut notices {
                // User messages belong to the notice preceding them in this
                // controller's journal, up to its next notice. Consumption
                // updates preserve rowid, so replies survive manager turns.
                let notice_id = notice["id"].as_str().unwrap_or_default();
                let replies = load_table_filtered_params::<Value>(
                    conn,
                    "governance_records",
                    "id IN (SELECT reply.id FROM governance_records reply WHERE reply.type='controller_input' AND reply.definition_id=?1 AND json_extract(reply.data,'$.actor.kind')='human' AND reply.rowid>(SELECT rowid FROM governance_records WHERE id=?2) AND reply.rowid<coalesce((SELECT min(rowid) FROM governance_records WHERE type='controller_interaction' AND definition_id=?1 AND rowid>(SELECT rowid FROM governance_records WHERE id=?2)),9223372036854775807) ORDER BY reply.rowid DESC LIMIT 20)",
                    &[&key.id, &notice_id],
                )?;
                let mut feedback = replies.iter().map(|reply| json!({
                    "id": reply["id"],
                    "input": reply["data"]["input"],
                })).collect::<Vec<_>>();
                let controller_inputs = feedback.iter().filter_map(|reply| reply["input"].as_str().map(str::to_owned)).collect::<std::collections::BTreeSet<_>>();
                let references = ["materials", "evidence"].into_iter().flat_map(|field| notice["data"]["interaction"][field].as_array().into_iter().flatten()).filter_map(|reference| Some((reference["instance_id"].as_str()?.to_owned(), reference["execution_id"].as_str()?.to_owned()))).collect::<std::collections::BTreeSet<_>>();
                for (instance, execution) in references {
                    let inputs = load_table_filtered_params::<Value>(
                        conn,
                        "governance_records",
                        "id IN (SELECT reply.id FROM governance_records reply WHERE reply.type='workflow_intent' AND reply.definition_id=?1 AND json_extract(reply.data,'$.method')='conversation.send' AND json_extract(reply.data,'$.configured')=1 AND NOT EXISTS(SELECT 1 FROM governance_records material WHERE material.type='workflow_material_input' AND material.definition_id=?1 AND json_extract(reply.data,'$.command.payload.client_message_id')=material.definition_id||':'||json_extract(material.data,'$.sequence')) AND reply.rowid>(SELECT rowid FROM governance_records WHERE id=?2) AND EXISTS(SELECT 1 FROM governance_records decision WHERE decision.type='workflow_decision' AND json_extract(decision.data,'$.operation')='input' AND json_extract(decision.data,'$.execution_id')=?1 AND json_extract(decision.data,'$.actor.kind') IN ('human','controller') AND decision.rowid>reply.rowid) AND reply.rowid<coalesce((SELECT min(later.rowid) FROM governance_records later WHERE later.type='controller_interaction' AND later.definition_id=?3 AND later.rowid>(SELECT rowid FROM governance_records WHERE id=?2) AND (EXISTS(SELECT 1 FROM json_each(later.data,'$.interaction.evidence') reference WHERE json_extract(reference.value,'$.execution_id')=?1) OR EXISTS(SELECT 1 FROM json_each(later.data,'$.interaction.materials') reference WHERE json_extract(reference.value,'$.execution_id')=?1))),9223372036854775807) ORDER BY reply.rowid DESC LIMIT 20)",
                        &[&execution, &notice_id, &key.id],
                    )?;
                    for input in inputs {
                        let raw = &input["data"]["command"]["payload"]["input"];
                        let task = match source_views::task_descriptor(raw)? {
                            Some(task) => task,
                            None => match raw.as_str().and_then(|text| serde_json::from_str::<Value>(text).ok()) {
                                Some(task) => task,
                                None => continue,
                            },
                        };
                        if task["source"]["workflow_instance_id"] != instance
                            || task["source"]["execution_id"] != execution
                            || (!notice["data"]["plan_revision_id"].is_null()
                                && task["source"]["plan_revision_id"] != notice["data"]["plan_revision_id"])
                        {
                            continue;
                        }
                        if let Some(text) = task["supplemental_input"].as_str().filter(|text| !text.is_empty() && !controller_inputs.contains(*text)) {
                            feedback.push(json!({"id":input["id"],"input":text}));
                        }
                    }
                }
                notice["feedback"] = json!(feedback);
            }
            Ok(Some(json!(notices)))
        }
        "stuck_managers"=>runtime_queries::stuck_managers(conn,&key.id).map(Some),
        "controller_rejected_reviews"=>runtime_queries::controller_rejected_reviews(conn,&key.id).map(Some),
        "controller_dialogue_event" => {
            let (root, event): (String, u64) = serde_json::from_str(&key.id).map_err(storage)?;
            workflow_events::dialogue_source(conn, &root, event)
        }
        "controller_runtime_events"=>{
            let (root,cursor):(String,u64)=serde_json::from_str(&key.id).map_err(storage)?;
            let mut q=conn.prepare_cached("SELECT id,target,kind,detail,time FROM events WHERE kind='workflow.runtime' AND json_extract(CASE WHEN kind='workflow.runtime' AND json_valid(detail) THEN detail ELSE '{}' END,'$.root_instance_id')=?1 AND id>?2 ORDER BY id LIMIT 32").map_err(storage)?;
            let events=q.query_map(rusqlite::params![root,cursor],|r|Ok(json!({"id":r.get::<_,u64>(0)?,"target":r.get::<_,String>(1)?,"kind":r.get::<_,String>(2)?,"detail":r.get::<_,String>(3)?,"time":r.get::<_,u64>(4)?}))).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;
            let head:u64=conn.cached_row("SELECT coalesce(max(id),0) FROM events WHERE kind='workflow.runtime' AND json_extract(CASE WHEN kind='workflow.runtime' AND json_valid(detail) THEN detail ELSE '{}' END,'$.root_instance_id')=?1",[&root],|r|r.get(0)).map_err(storage)?;
            Ok(Some(json!({"events":events,"head":head})))
        }
        "workflow_root_event"=>{
            conn.cached_row("SELECT coalesce(max(e.id),0) FROM events e WHERE e.target IN (SELECT id FROM governance_records WHERE type='workflow_instance' AND json_extract(data,'$.root_instance_id')=?1)",[&key.id],|r|r.get::<_,u64>(0)).map(|cursor|Some(json!({"cursor":cursor}))).map_err(storage)
        }
        "workflow_root_decisions"=>{
            let mut q=conn.prepare_cached("SELECT json_object('id',d.id,'instance_id',d.definition_id,'status',json_extract(d.data,'$.status'),'decision_ref',json_extract(d.data,'$.decision_ref'),'operation',json_extract(d.data,'$.request.operation')) FROM governance_records d WHERE d.type='workflow_pending_decision' AND d.definition_id IN (SELECT id FROM governance_records WHERE type='workflow_instance' AND json_extract(data,'$.root_instance_id')=?1) ORDER BY d.rowid DESC LIMIT 32").map_err(storage)?;
            let rows=q.query_map([&key.id],|r|r.get::<_,String>(0)).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?.into_iter().map(|s|serde_json::from_str::<Value>(&s).map_err(storage)).collect::<Result<Vec<_>>>()?;Ok(Some(json!(rows)))
        }
        "workflow_members"=>{
            let (root,after,limit):(String,String,u64)=serde_json::from_str(&key.id).map_err(storage)?;require((1..=32).contains(&limit),"流程成员页超过预算")?;
            let mut q=conn.prepare_cached("SELECT id FROM governance_records WHERE type='workflow_instance' AND json_extract(data,'$.root_instance_id')=?1 AND id>?2 ORDER BY id LIMIT ?3").map_err(storage)?;let ids=q.query_map(rusqlite::params![root,after,limit],|r|r.get::<_,String>(0)).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;Ok(Some(json!(ids)))
        }
        "workflow_open_members" => {
            // The partial index of open runs answers this. No run is parsed.
            let mut query = conn.prepare_cached(
                "SELECT id FROM main.governance_records WHERE type='workflow_instance' AND json_extract(data,'$.root_instance_id')=?1
                   AND coalesce(json_extract(data,'$.status'),'') NOT IN ('completed','cancelled') ORDER BY id",
            ).map_err(storage)?;
            let ids = query
                .query_map([&key.id], |row| row.get::<_, String>(0))
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?;
            Ok(Some(json!(ids)))
        }
        "workflow_tree_status" => {
            let raw: String = conn.cached_row(
                "SELECT json_group_array(json_object('id',id,'status',json_extract(data,'$.status'),
                   'parent_execution_id',json_extract(data,'$.parent_execution_id'),
                   'paused',json(coalesce(data -> '$.paused','false')),
                   'cancel_requested',json(coalesce(data -> '$.cancel_requested','false'))) ORDER BY id)
                 FROM (SELECT id,data FROM governance_records WHERE type='workflow_instance'
                   AND json_extract(data,'$.root_instance_id')=?1 ORDER BY id)",
                [&key.id], |row| row.get(0),
            ).map_err(storage)?;
            serde_json::from_str(&raw).map(Some).map_err(storage)
        }
        "workflow_delegated_nodes" => {
            let (instance, driver, plan, controller, epoch, driver_epoch): (String, String, String, String, u64, u64) =
                serde_json::from_str(&key.id).map_err(storage)?;
            let mut query = conn.prepare_cached(
                "SELECT DISTINCT n.value FROM governance_records g, json_each(g.data,'$.node_ids') n
                 WHERE g.type='workflow_segment' AND g.definition_id=?1
                   AND ((json_type(g.data,'$.scope')='object'
                         AND json_extract(g.data,'$.status') IN ('active','stopped'))
                   OR (json_extract(g.data,'$.status')='active'
                   AND json_extract(g.data,'$.driver_id')=?2
                   AND json_extract(g.data,'$.plan_revision_id')=?3
                   AND json_extract(g.data,'$.driver_epoch')=?6
                   AND json_extract(g.data,'$.driver_mode') IN ('agent-workflow','agent-auto')
                   AND json_extract(g.data,'$.operations')<json_extract(g.data,'$.max_operations')
                   AND (json_extract(g.data,'$.actor.kind')='human'
                        OR (json_extract(g.data,'$.actor.kind')='controller'
                          AND json_extract(g.data,'$.actor.controller_id')=?4
                          AND json_extract(g.data,'$.actor.epoch')=?5))))",
            ).map_err(storage)?;
            let nodes = query.query_map(rusqlite::params![instance, driver, plan, controller, epoch, driver_epoch], |r| r.get::<_, String>(0))
                .map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;
            Ok(Some(json!(nodes)))
        }
        "workflow_change_for_plan"=>{
            let (instance,plan):(String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_change' AND definition_id=?1 AND json_extract(data,'$.status')='applied' AND json_extract(data,'$.new_plan_revision_id')=?2 ORDER BY id LIMIT 1)",&[&instance,&plan])?.into_iter().next())
        }
        "workflow_tree_waits"=>{let (root,execution,since):(String,String,u64)=serde_json::from_str(&key.id).map_err(storage)?;workflow_observations::waits(conn,&root,&execution,since).map(Some)}
        "workflow_history_source"=>Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_execution_history' AND definition_id=?1 ORDER BY rowid DESC LIMIT 1)",&[&key.id])?.into_iter().next()),
        "workflow_completion_source"=>{
            let (instance,plan):(String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_completion' AND definition_id=?1 AND json_extract(data,'$.plan_revision_id')=?2 ORDER BY id LIMIT 1)",&[&instance,&plan])?.into_iter().next())
        }
        "workflow_turn_observation"=>workflow_observations::turn(conn,&key.id),
        "turn_status_reason"=>conn.cached_row("SELECT json_object('content',substr(content,1,4096)) FROM conversation_events WHERE turn_id=?1 AND kind='status' ORDER BY CASE WHEN json_valid(content) THEN json_type(content,'$.code')='text' ELSE 0 END DESC,sequence DESC LIMIT 1",[&key.id],|r|r.get::<_,String>(0)).optional().map_err(storage)?.map(|s|serde_json::from_str(&s).map_err(storage)).transpose(),
        "workflow_pause_intervals"|"workflow_wait_intervals"=>{
            let (owner,since):(String,u64)=serde_json::from_str(&key.id).map_err(storage)?;let kind=if key.kind=="workflow_pause_intervals"{"workflow_pause_interval"}else{"workflow_wait_interval"};
            let rows=load_table_filtered_params::<Value>(conn,"governance_records","id IN (SELECT id FROM governance_records WHERE type=?1 AND definition_id=?2 AND (json_extract(data,'$.finished') IS NULL OR CAST(json_extract(data,'$.finished') AS INTEGER)>=?3) ORDER BY CAST(json_extract(data,'$.started') AS INTEGER),id LIMIT 1025)",&[&kind,&owner,&since])?;require(rows.len()<=1024,"原执行等待区间超过预算")?;Ok(Some(json!(rows)))
        }
        "workflow_active_wait"=>Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_wait_interval' AND definition_id=?1 AND json_extract(data,'$.finished') IS NULL ORDER BY id LIMIT 1)",&[&key.id])?.into_iter().next()),
        "workflow_publication_repair_count"=>{
            let (project,instance,node):(String,String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            // Preserve legacy spend records. A new retry counts once the
            // scheduler actually starts inspecting the original operation.
            conn.cached_row(r#"
                SELECT coalesce((
                    SELECT sum(json_extract(data,'$.used')) FROM governance_records
                    WHERE type='source_publication_retry_budget' AND definition_id=?2 AND owner_project=?1
                    AND json_extract(data,'$.node_id')=?3
                ),0) + (
                    SELECT count(*) FROM governance_records request
                    JOIN governance_records attempt ON attempt.id='workflow-reconciliation-attempt:'||request.id
                        AND attempt.type='workflow_reconciliation_attempt'
                    WHERE request.type='workflow_reconciliation' AND request.owner_project=?1
                        AND json_extract(request.data,'$.instance_id')=?2 AND json_extract(request.data,'$.node_id')=?3
                        AND json_extract(request.data,'$.resolution')='retry_source_publication'
                )
            "#,rusqlite::params![project,instance,node],|r|r.get::<_,u64>(0))
                .map(|count|Some(json!({"count":count}))).map_err(storage)
        }
        "workflow_logical_retries"=>{
            let (project,instance,node,execution):(String,String,String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            // The current execution is included for reporting. A started
            // attempt moved to history remains the same attempt, even across
            // a new round or a replacement Agent, until one delivers. What was sent
            // back then uses the rework budget of the review instead: the attempts it
            // took are settled, and the next failure still has all its retries.
            // A turn the provider refused before any output is not an attempt either, nor is one
            // that ended because the Host was stopped: neither says anything about the step.
            // What a person had done again is their decision. The automatic attempts count from there.
            const REFUSED: &str = "EXISTS (SELECT 1 FROM conversation_events e WHERE e.turn_id=t.id AND e.kind='status'
                AND CASE WHEN json_valid(e.content) THEN json_extract(e.content,'$.provider_limit.effect')='none'
                    AND json_extract(e.content,'$.provider_limit.kind') IN ('quota','throttled','platform','unreachable')
                  ELSE e.content='host_shutdown_stopped_writer_outcome_unknown' END)";
            let sql = r#"
                WITH history AS (
                    SELECT rowid AS place, data, refs FROM governance_records
                     WHERE type='workflow_execution_history' AND owner_project=?1
                       AND json_extract(data,'$.workflow_instance_id')=?2
                       AND json_extract(data,'$.node_id')=?3
                ), repairs AS (
                    SELECT rowid AS place, data FROM governance_records
                     WHERE type='workflow_repair_attempt' AND definition_id=?2||':'||?3 AND owner_project=?1
                ), settled AS (
                    SELECT coalesce(max(place),0) AS place FROM (
                        SELECT place FROM history WHERE json_extract(refs,'$.by_person')=1
                            OR (json_extract(data,'$.status') IN ('completed','awaiting_acceptance')
                                AND coalesce(json_extract(data,'$.outputs'),'{}')<>'{}')
                        UNION ALL SELECT place FROM repairs WHERE json_extract(data,'$.by_person')=1)
                ), attempts AS (
                    SELECT data, refs, 0 AS current FROM history
                     WHERE place>(SELECT place FROM settled)
                    UNION ALL
                    SELECT step.value, '{}', 1 FROM governance_records g, json_each(g.data,'$.steps') step
                     WHERE g.id=?2 AND g.owner_project=?1 AND json_extract(step.value,'$.id')=?4
                ), observed AS (
                    SELECT json_extract(a.data,'$.id') AS execution_id, current, coalesce(json_extract(a.refs,'$.physically_started'),
                        CASE WHEN json_extract(a.data,'$.started') IS NULL THEN 0
                             WHEN json_extract(a.data,'$.session_id') IS NOT NULL THEN EXISTS (
                                 SELECT 1 FROM turns t WHERE t.session_id=json_extract(a.data,'$.session_id')
                                   AND t.started IS NOT NULL
                                   AND substr(t.client_message_id,1,length(json_extract(a.data,'$.id'))+1)=json_extract(a.data,'$.id')||':'
                                   AND NOT @refused
                             )
                             WHEN json_extract(a.data,'$.tool_call_id') IS NOT NULL THEN EXISTS (
                                 SELECT 1 FROM governance_records c WHERE c.id=json_extract(a.data,'$.tool_call_id')
                                   AND (json_extract(c.data,'$.started') IS NOT NULL
                                        OR json_extract(c.data,'$.status')='succeeded')
                             )
                             ELSE json_extract(a.data,'$.status') IN ('completed','awaiting_acceptance','waiting_confirmation')
                        END) AS started
                    FROM attempts a
                )
                SELECT coalesce(sum(started),0) + (
                    SELECT count(*) FROM repairs repair
                    JOIN turns t ON t.session_id=json_extract(repair.data,'$.session_id')
                         AND t.client_message_id=json_extract(repair.data,'$.client_message_id')
                     WHERE repair.place>(SELECT place FROM settled)
                       AND json_extract(repair.data,'$.charge_turn')=1 AND t.started IS NOT NULL
                       AND NOT @refused
                ), coalesce(max(CASE WHEN current=1 THEN started END),0)
                  FROM (SELECT max(current) AS current,max(started) AS started FROM observed GROUP BY execution_id)
            "#.replace("@refused",REFUSED);
            conn.cached_row(&sql,rusqlite::params![project,instance,node,execution],|r| Ok((r.get::<_,u64>(0)?,r.get::<_,bool>(1)?)))
                .map(|(started,current)|Some(json!({"started":started,"current_started":current,"count":started.saturating_sub(1)}))).map_err(storage)
        }
        "workflow_rust_retries"=>{
            let (project,instance,node):(String,String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            conn.cached_row(r#"
                SELECT count(DISTINCT decision.id) FROM governance_records decision
                JOIN governance_records history ON history.type='workflow_execution_history'
                    AND history.definition_id=json_extract(decision.data,'$.execution_id')
                    AND history.owner_project=?1
                WHERE decision.type='workflow_decision' AND decision.definition_id=?2 AND decision.owner_project=?1
                    AND json_extract(decision.data,'$.operation')='retry'
                    AND json_extract(decision.data,'$.actor.kind')='driver'
                    AND json_extract(history.data,'$.workflow_instance_id')=?2
                    AND json_extract(history.data,'$.node_id')=?3
            "#,rusqlite::params![project,instance,node],|r|r.get::<_,u64>(0))
                .map(|count|Some(json!({"count":count}))).map_err(storage)
        }
        "workflow_session_rounds"=>workflow_observations::session_rounds(conn, &key.id).map(Some),
        "workflow_round_messages"=>workflow_observations::round_messages(conn, &key.id).map(Some),
        "workflow_operation_attempts"=>workflow_observations::operation_attempts(conn, &key.id).map(Some),
        "workflow_signed_decisions" => runtime_queries::signed_decisions(conn, &key.id).map(Some),
        "workflow_repair_history"=>{
            let (project,logical):(String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            let mut statement=conn.prepare_cached(r#"
                SELECT json_object(
                    'id',a.id,'record',json(a.data),
                    'started',coalesce(t.started,json_extract(p.data,'$.started'),
                        CASE WHEN json_extract(p.data,'$.status')='succeeded' THEN p.created_at END),
                    'turn_id',t.id,'call_id',p.id,'status',coalesce(t.status,json_extract(p.data,'$.status')),
                    'result',json(coalesce(r.data,CASE WHEN p.id IS NOT NULL THEN json_object(
                        'origin','platform_call','status',json_extract(p.data,'$.status'),
                        'code',json_extract(p.data,'$.error.code'),
                        'summary',substr(json_extract(p.data,'$.error.message'),1,512)) END))
                )
                FROM governance_records a
                LEFT JOIN turns t ON t.session_id=coalesce(json_extract(a.data,'$.session_id'), (
                    SELECT s.definition_id FROM governance_records s
                    WHERE s.type='configured_session' AND s.owner_project=?1
                      AND json_extract(s.data,'$.execution_id')=json_extract(a.data,'$.execution_id')
                    LIMIT 1
                )) AND t.client_message_id=json_extract(a.data,'$.client_message_id')
                LEFT JOIN governance_records p ON p.id=json_extract(a.data,'$.execution_id')
                    AND p.type='platform_call' AND p.owner_project=?1
                LEFT JOIN governance_records r ON r.id='workflow-repair-result:'||a.id AND r.type='workflow_repair_result'
                WHERE a.type='workflow_repair_attempt' AND a.definition_id=?2 AND a.owner_project=?1
                ORDER BY (t.started IS NOT NULL OR json_extract(p.data,'$.started') IS NOT NULL
                    OR json_extract(p.data,'$.status')='succeeded') DESC NULLS LAST,a.rowid DESC LIMIT 128
            "#).map_err(storage)?;
            let encoded=statement.query_map(rusqlite::params![project,logical],|r|r.get::<_,String>(0)).map_err(storage)?;
            let rows=encoded.map(|r|serde_json::from_str(&r.map_err(storage)?).map_err(storage)).collect::<Result<Vec<Value>>>()?;
            Ok(Some(json!(rows)))
        }
        "workflow_last_outputs"=>{
            let (instance,node):(String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_execution_history' AND json_extract(data,'$.workflow_instance_id')=?1 AND json_extract(data,'$.node_id')=?2 AND json_extract(data,'$.outputs')!='{}' ORDER BY CAST(json_extract(data,'$.round') AS INTEGER) DESC,CAST(json_extract(data,'$.sequence') AS INTEGER) DESC,CAST(json_extract(data,'$.finished') AS INTEGER) DESC LIMIT 1)",&[&instance,&node])?.into_iter().next())
        }
        "provider_turn_pending"=>Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT p.id FROM governance_records o JOIN governance_records p ON p.type='provider_poll_pending' AND p.definition_id=o.id AND json_extract(p.data,'$.status')='prepared' WHERE o.type='provider_poll_observation' AND o.definition_id=?1 ORDER BY p.rowid LIMIT 1)",&[&key.id])?.into_iter().next()),
        "workflow_snapshot_checkpoint"=>{
            let (instance,owner,workspace,revision,handlers):(String,String,String,String,Vec<String>)=serde_json::from_str(&key.id).map_err(storage)?;
            let handlers=json!(handlers).to_string();
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT o.id FROM governance_records o JOIN governance_records c ON c.id=json_extract(o.data,'$.provenance.call_id') AND c.type='platform_call' WHERE o.type='workflow_output' AND o.immutable=1 AND json_extract(o.data,'$.value.owner_id')=?2 AND json_extract(o.data,'$.value.workspace_id')=?3 AND json_extract(o.data,'$.value.revision')=?4 AND json_extract(o.data,'$.provenance.kind')='platform' AND json_extract(o.data,'$.provenance.tool') IN (SELECT value FROM json_each(?5)) AND json_extract(c.data,'$.request.instance_id')=?1 AND json_extract(c.data,'$.status')='succeeded' ORDER BY o.rowid DESC LIMIT 1)",&[&instance,&owner,&workspace,&revision,&handlers])?.into_iter().next())
        }
        "workflow_reconciliation_active"=>Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_reconciliation' AND definition_id=?1 AND json_extract(data,'$.status') IN ('prepared','inspecting') ORDER BY id LIMIT 1)",&[&key.id])?.into_iter().next()),
        "workflow_inspection_observations"=>{
            // Only inspect immutable attempts for one physical operation. Their
            // payloads are restored and verified by the reader, not in SQLite.
            let mut q=conn.prepare_cached(r#"
                SELECT o.id FROM governance_records r
                JOIN governance_records a ON a.id='workflow-reconciliation-attempt:'||r.id
                  AND a.type='workflow_reconciliation_attempt'
                JOIN governance_records o ON o.type='workflow_reconciliation_observation'
                  AND o.definition_id=a.id AND o.owner_project=r.owner_project
                WHERE r.type='workflow_reconciliation' AND r.definition_id=?1
                  AND json_extract(a.data,'$.resolution')='inspect'
                ORDER BY o.id
            "#).map_err(storage)?;
            let ids=q.query_map([&key.id],|r|r.get::<_,String>(0)).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;
            Ok(Some(json!(ids)))
        }
        "workflow_reconciliation_latest"=>Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_reconciliation' AND definition_id=?1 ORDER BY rowid DESC LIMIT 1)",&[&key.id])?.into_iter().next()),
        "workflow_stop_source"=>Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT s.id FROM governance_records s WHERE s.type IN ('workflow_stop','workflow_stop_reassertion') AND s.definition_id=?1 AND NOT EXISTS(SELECT 1 FROM governance_records r WHERE r.type='workflow_stop_reconciliation' AND r.definition_id=s.id AND r.immutable=1 AND json_extract(r.data,'$.issuer')='kernel_workspace_reconciliation') ORDER BY s.rowid DESC LIMIT 1)",&[&key.id])?.into_iter().next()),
        "session_active_turns"=>{
            let rows=load_table_filtered_params::<Value>(conn,"turns","id IN (SELECT id FROM turns WHERE session_id=?1 AND status NOT IN ('completed','failed','cancelled') ORDER BY id LIMIT 65)",&[&key.id])?;require(rows.len()<=64,"原会话活动轮次超过预算")?;Ok(Some(json!(rows)))
        }
        "workflow_capacity"=>{
            let _span = crate::performance::Span::new("workflow.budget.capacity");
            let (instance,root):(String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            let default_limit=WorkflowScheduling::default().max_concurrency as u64;
            conn.cached_row(
                "WITH members AS (
                    SELECT i.id,i.data,coalesce(json_extract(i.data,'$.plan.document'),w.data) AS document
                    FROM governance_records i
                    LEFT JOIN source_definitions w ON w.type='workflow' AND w.reference=coalesce(
                        json_extract(i.data,'$.plan.workflow_ref'),json_extract(i.data,'$.workflow_ref'))
                    WHERE i.type='workflow_instance' AND json_extract(i.data,'$.root_instance_id')=?2
                ), steps AS (
                    SELECT m.id,CASE WHEN json_extract(s.value,'$.status') IN ('running','needs_reconciliation')
                        AND EXISTS(SELECT 1 FROM json_each(m.document,'$.steps') n
                            WHERE json_extract(n.value,'$.key')=json_extract(s.value,'$.step')
                            AND json_extract(n.value,'$.executor.type') IN ('agent','tool'))
                    THEN 1 ELSE 0 END AS reserved
                    FROM members m,json_each(m.data,'$.steps') s
                )
                SELECT json_object('instance',coalesce(sum(CASE WHEN id=?1 THEN reserved ELSE 0 END),0),
                    'root',coalesce(sum(reserved),0),'steps',count(*),'root_limit',coalesce(
                        (SELECT json_extract(document,'$.scheduling.max_concurrency') FROM members WHERE id=?2),?3))
                FROM steps",
                rusqlite::params![instance,root,default_limit],|r|r.get::<_,String>(0)
            ).map_err(storage).and_then(|s|serde_json::from_str(&s).map(Some).map_err(storage))
        }
        "workflow_any_active_owner"=>conn.cached_row("SELECT EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_instance' AND json_extract(data,'$.owner_id')=?1 AND json_extract(data,'$.status') NOT IN ('completed','cancelled'))",[&key.id],|r|r.get::<_,bool>(0)).map(|active|Some(json!({"active":active}))).map_err(storage),
        "controller_owner_source"=>{
            let (owner,workspace):(String,bool)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_controller' AND json_extract(data,'$.owner_id')=?1 AND coalesce(json_extract(data,'$.workspace_only'),0)=?2 AND json_extract(data,'$.status')!='closed' ORDER BY rowid DESC LIMIT 1)",&[&owner,&workspace])?.into_iter().next())
        }
        "workflow_governed_owner"=>conn.cached_row("SELECT EXISTS(SELECT 1 FROM governance_records i WHERE i.type='workflow_instance' AND (json_extract(i.data,'$.owner_id')=?1 OR json_extract(i.data,'$.owner_id')=(SELECT json_extract(json_extract(e.data,'$.payload'),'$.origin.owner_id') FROM governance_records e WHERE e.type='domain_entity' AND json_extract(json_extract(e.data,'$.payload'),'$.id')=?1 LIMIT 1)) AND EXISTS(SELECT 1 FROM governance_records g WHERE g.type='workflow_instance' AND json_extract(g.data,'$.root_instance_id')=json_extract(i.data,'$.root_instance_id') AND json_extract(g.data,'$.human_governance')=1))",[&key.id],|r|r.get::<_,bool>(0)).map(|governed|Some(json!({"governed":governed}))).map_err(storage),
        "retry_draft_lint_calls"=>{
            let rows=load_table_filtered_params::<Value>(conn,"governance_records",
                "id IN (SELECT id FROM governance_records WHERE type='platform_call'
                AND coalesce(json_extract(data,'$.request.caller.execution_id'),definition_id)=?1
                AND json_extract(data,'$.status')='succeeded' AND name='spec.lint'
                ORDER BY rowid DESC LIMIT 32)",&[&key.id])?;
            Ok(Some(json!(rows.into_iter().rev().collect::<Vec<_>>())))
        }
        "step_platform_calls"=>{
            let rows=load_table_filtered_params::<Value>(conn,"governance_records","id IN (SELECT id FROM governance_records WHERE type='platform_call' AND coalesce(json_extract(data,'$.request.caller.execution_id'),definition_id)=?1 AND json_extract(data,'$.status') NOT IN ('succeeded','failed','cancelled') ORDER BY id LIMIT 65)",&[&key.id])?;
            require(rows.len()<=64,"单个执行活动平台调用超出预算")?;Ok(Some(json!(rows)))
        }
        // What the Agent of one step really asked the platform to do, by handler.
        "step_platform_effects"=>{
            let mut calls=conn.prepare_cached("SELECT DISTINCT coalesce(json_extract(data,'$.handler'),'') FROM governance_records WHERE type='platform_call' AND coalesce(json_extract(data,'$.request.caller.execution_id'),definition_id)=?1 AND coalesce(json_extract(data,'$.remote_effect'),'')<>'not_applied' ORDER BY 1").map_err(storage)?;
            let handlers=calls.query_map([&key.id],|r|r.get::<_,String>(0)).map_err(storage)?.collect::<std::result::Result<Vec<_>,_>>().map_err(storage)?;
            Ok(Some(json!(handlers)))
        }
        "workflow_driver_root"|"workflow_children_source"=>{
            let kind=if key.kind=="workflow_driver_root"{"workflow_driver"}else{"workflow_children"};
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type=?1 AND definition_id=?2 ORDER BY rowid DESC LIMIT 1)",&[&kind,&key.id])?.into_iter().next())
        }
        "workflow_change_pending"=>Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT c.id FROM governance_records c JOIN governance_records i ON i.id=c.definition_id AND i.type='workflow_instance' JOIN governance_records target ON target.id=?1 AND target.type='workflow_instance' WHERE c.type='workflow_change' AND json_extract(c.data,'$.status') IN ('prepared','waiting_quiescence') AND json_extract(i.data,'$.root_instance_id')=json_extract(target.data,'$.root_instance_id') ORDER BY c.id LIMIT 1)",&[&key.id])?.into_iter().next()),
        "workflow_governed"=>conn.cached_row("SELECT EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_instance' AND json_extract(data,'$.root_instance_id')=?1 AND json_extract(data,'$.human_governance')=1)",[&key.id],|r|r.get::<_,bool>(0)).map(|governed|Some(json!({"governed":governed}))).map_err(storage),
        "workflow_active_owner"=>conn.cached_row(&format!("SELECT {}",crate::domain_entity_page::active_root_workflows("?1", None)),[&key.id],|r|r.get::<_,bool>(0)).map(|active|Some(json!({"active":active}))).map_err(storage),
        "domain_project_busy"=>scheduling_read::domain_project_activity(conn,&key.id).map(Some),
        "domain_project_running_workflow"=>runtime_queries::domain_workflow_running(conn,&key.id)
            .map(|active|Some(json!({"active":active}))),
        "workflow_active_pause"=>Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_pause_interval' AND definition_id=?1 AND json_extract(data,'$.finished') IS NULL ORDER BY id LIMIT 1)",&[&key.id])?.into_iter().next()),
        "segment_lease_active"=>conn.cached_row("SELECT EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_segment' AND id=?1 AND json_extract(data,'$.status')='active' AND json_extract(data,'$.scope.expires_at')>CAST(unixepoch('subsec')*1000 AS INTEGER))",[&key.id],|r|r.get::<_,bool>(0)).map(|active|Some(json!({"active":active}))).map_err(storage),
        "driver_lease_active"=>{
            let (driver,epoch):(String,u64)=serde_json::from_str(&key.id).map_err(storage)?;
            conn.cached_row("SELECT EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_driver' AND id=?1 AND json_extract(data,'$.mode')='rust' AND json_extract(data,'$.epoch')=?2 AND json_extract(data,'$.expires_at')>=CAST(unixepoch('subsec')*1000 AS INTEGER))",rusqlite::params![driver,epoch],|r|r.get::<_,bool>(0)).map(|active|Some(json!({"active":active}))).map_err(storage)
        }
        "controller_turn_input"=>{
            let (controller,epoch,turn):(String,u64,String)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT g.id FROM governance_records g JOIN turns t ON t.id=?3 AND t.client_message_id=json_extract(g.data,'$.command.payload.client_message_id') WHERE g.type='workflow_intent' AND g.definition_id=?1 AND json_extract(g.data,'$.method')='conversation.send' AND json_extract(g.data,'$.command.payload.controller_epoch')=?2 AND json_extract(g.data,'$.command.target')=t.session_id ORDER BY g.id LIMIT 1)",&[&controller,&epoch,&turn])?.into_iter().next())
        }
        "platform_workspace_grant"=>{
            let (root,workspace,revision,handler):(String,String,String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='platform_call' AND json_extract(data,'$.root_instance_id')=?1 AND json_extract(data,'$.handler')=?4 AND json_extract(data,'$.receipt.workspace_id')=?2 AND json_extract(data,'$.receipt.revision')=?3 AND json_extract(data,'$.status')='succeeded' ORDER BY id LIMIT 1)",&[&root,&workspace,&revision,&handler])?.into_iter().next())
        }
        "platform_receipt"=>{
            let (root,handler,digest):(String,String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='platform_call' AND json_extract(data,'$.root_instance_id')=?1 AND json_extract(data,'$.handler')=?2 AND json_extract(data,'$.receipt_digest')=?3 AND json_extract(data,'$.status')='succeeded' ORDER BY id LIMIT 1)",&[&root,&handler,&digest])?.into_iter().next())
        }
        "workflow_waiver"=>{
            let (plan,node,requirement):(String,String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_waiver' AND json_extract(data,'$.plan_revision_id')=?1 AND json_extract(data,'$.node_id')=?2 AND json_extract(data,'$.requirement')=?3 ORDER BY id LIMIT 1)",&[&plan,&node,&requirement])?.into_iter().next())
        }
        "work_configuration_source"=>Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='work_configuration' AND definition_id=?1 AND coalesce(json_extract(data,'$.execution_only'),0)=0 ORDER BY version DESC LIMIT 1)",&[&key.id])?.into_iter().next()),
        "platform_observation_head"=>{
            let (effect,phase):(String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='platform_effect_observation' AND definition_id=?1 AND json_extract(data,'$.phase')=?2 ORDER BY id LIMIT 1)",&[&effect,&phase])?.into_iter().next())
        }
        "controller_turn_calls"=>conn.cached_row("SELECT count(*) FROM governance_records WHERE type='controller_tool_call' AND json_extract(data,'$.turn_id')=?1",[&key.id],|r|r.get::<_,u64>(0)).map(|count|Some(json!({"count":count}))).map_err(storage),
        "workflow_confirmations"=>{
            let rows=load_table_filtered_params::<Value>(conn,"governance_records","id IN (SELECT id FROM governance_records WHERE type='workflow_confirmation' AND definition_id=?1 ORDER BY rowid LIMIT 65)",&[&key.id])?;
            require(rows.len()<=64,"同一执行的确认记录超过读取预算")?;Ok(Some(json!(rows)))
        }
        "configured_session_source"|"controller_session_source"|"workflow_command_intent"|"session_latest_turn"=>{
            let (table,predicate)=match key.kind.as_str(){
                "configured_session_source"=>("governance_records","type='configured_session' AND definition_id=?1"),
                "controller_session_source"=>("governance_records","type='controller_session' AND definition_id=?1"),
                // The type is a constant: the index on the command only covers this type.
                "workflow_command_intent"=>("governance_records","type='workflow_intent' AND json_extract(data,'$.command.command_id')=?1"),
                _=>("turns","session_id=?1"),
            };
            let selected=format!("id=(SELECT id FROM {table} WHERE {predicate} ORDER BY rowid DESC LIMIT 1)");
            Ok(load_table_filtered_params::<Value>(conn,table,&selected,&[&key.id])?.into_iter().next())
        }
        "extension_owner_eligible" => {
            let (extension,project,resource_type,owner):(String,String,String,String)=extension_ledger::decode_key(key)?;
            let entity_key = domain_entity_key(&project, &owner);
            let eligible:bool=conn.cached_row("SELECT EXISTS(SELECT 1 FROM governance_records WHERE id=?1 AND type='domain_entity' AND owner_project=?2 AND json_extract(data,'$.deleted') IS NOT 1) AND NOT EXISTS(SELECT 1 FROM extension_resources WHERE project_id=?2 AND owner_id=?3 AND extension_id=?4 AND resource_type=?5)",rusqlite::params![entity_key,project,owner,extension,resource_type],|r|r.get(0)).map_err(storage)?;
            Ok(Some(json!({"eligible":eligible})))
        }
        "project_live"=>conn.cached_row("SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND execution_mode='live')",[&key.id],|r|r.get::<_,bool>(0)).map(|live|Some(json!({"live":live}))).map_err(storage),
        "document_ownership"=>conn.cached_row("SELECT json_object('project_id',project_id) FROM documents WHERE id=?1",[&key.id],|r|r.get::<_,String>(0)).optional().map_err(storage)?.map(|s|serde_json::from_str(&s).map_err(storage)).transpose(),
        "workflow_output_scope"=>conn.cached_row("SELECT scope FROM governance_records WHERE id=?1 AND type='workflow_output' AND immutable=1",[&key.id],|r|r.get::<_,String>(0)).optional().map_err(storage)?.map(|s|serde_json::from_str::<Value>(&s).map(|scope|json!({"scope":scope})).map_err(storage)).transpose(),
        "document_successor"=>conn.cached_row("SELECT EXISTS(SELECT 1 FROM documents WHERE supersedes=?1)",[&key.id],|r|r.get::<_,bool>(0)).map(|exists|Some(json!({"exists":exists}))).map_err(storage),
        "proposal_successor"=>conn.cached_row("SELECT EXISTS(SELECT 1 FROM proposals WHERE supersedes=?1)",[&key.id],|r|r.get::<_,bool>(0)).map(|exists|Some(json!({"exists":exists}))).map_err(storage),
        "session_formal"=>conn.cached_row("SELECT EXISTS(SELECT 1 FROM governance_records WHERE type='configured_session' AND definition_id=?1)",[&key.id],|r|r.get::<_,bool>(0)).map(|formal|Some(json!({"formal":formal}))).map_err(storage),
        "session_input_state"=>conn.cached_row("SELECT json_object('active',json(CASE WHEN EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND status NOT IN ('completed','failed','cancelled')) THEN 'true' ELSE 'false' END),'permission_switch_pending',json(CASE WHEN EXISTS(SELECT 1 FROM governance_records WHERE type='permission_switch' AND definition_id=?1 AND json_extract(data,'$.status')!='adopted') THEN 'true' ELSE 'false' END),'configured',json(CASE WHEN EXISTS(SELECT 1 FROM governance_records WHERE type='configured_session' AND definition_id=?1) THEN 'true' ELSE 'false' END),'controller',json(CASE WHEN EXISTS(SELECT 1 FROM governance_records WHERE type='controller_session' AND definition_id=?1) THEN 'true' ELSE 'false' END))",[&key.id],|r|r.get::<_,String>(0)).map_err(storage).and_then(|s|serde_json::from_str(&s).map(Some).map_err(storage)),
        "discussion_live_turn" => conn.cached_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND status IN ('queued','dispatching','running','waiting_interaction'))",
            [&key.id], |r| r.get::<_,bool>(0),
        ).map(|active|Some(json!(active))).map_err(storage),
        "session_open_candidate"=>{
            let (owner,identity,instance,logical):(String,String,String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            Ok(load_table_filtered_params::<Value>(conn,"sessions","id=(SELECT s.id FROM sessions s JOIN source_definitions d ON d.reference=s.agent AND d.type='agent' WHERE s.owner_id=?1 AND coalesce((SELECT json_extract(a.data,'$.work_owner.id') FROM governance_records a WHERE a.id='agent-session:' || s.id AND a.type='agent_session'),s.owner_id)=?4 AND d.identity=?2 AND coalesce(json_extract(s.runtime_binding,'$.agent_configuration.instance_ref'),json_extract(s.runtime_binding,'$.agent_configuration.agent_instance_id'))=?3 AND json_extract(s.runtime_binding,'$.work_type')='discussion' AND NOT EXISTS(SELECT 1 FROM governance_records WHERE id='discussion-session-deleted:' || s.id) ORDER BY s.rowid DESC LIMIT 1)",&[&owner,&identity,&instance,&logical])?.into_iter().next())
        }
        "conversation_client"=>{
            let (session,client):(String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            conn.cached_row("SELECT json_object('id',t.id,'input',t.input,'input_digest',t.input_digest,'experience_refs',json(coalesce((SELECT json_extract(g.data,'$.experience_refs') FROM governance_records g WHERE g.type='conversation_context' AND g.definition_id=t.id ORDER BY g.rowid LIMIT 1),'[]'))) FROM turns t WHERE t.session_id=?1 AND t.client_message_id=?2",rusqlite::params![session,client],|r|r.get::<_,String>(0)).optional().map_err(storage)?.map(|s|serde_json::from_str(&s).map_err(storage)).transpose()
        }

        "owner_context"=>Ok(load_table_filtered_params::<Value>(conn,"contexts","id=(SELECT id FROM contexts WHERE owner_id=?1 ORDER BY rowid LIMIT 1)",&[&key.id])?.into_iter().next()),
        "owner_materials"=>{
            let owner:MaterialOwner=serde_json::from_str(&key.id).map_err(storage)?;
            let (predicate,args)=owner_documents(&owner);let mut q=conn.prepare_cached(&format!("SELECT id FROM documents WHERE {predicate} ORDER BY rowid")).map_err(storage)?;
            let ids=q.query_map(rusqlite::params_from_iter(args),|r|r.get::<_,String>(0)).map_err(storage)?.collect::<rusqlite::Result<Vec<_>>>().map_err(storage)?;
            Ok(Some(json!(ids)))
        }
        "proposal_turn"=>{
            let (tid,extract):(String,bool)=serde_json::from_str(&key.id).map_err(storage)?;
            let raw=conn.cached_row("SELECT json_object('id',id,'session_id',session_id,'project_id',project_id,'status',status) FROM turns WHERE id=?1",[&tid],|r|r.get::<_,String>(0)).optional().map_err(storage)?;
            let Some(raw)=raw else{return Ok(None);};let mut value:Value=serde_json::from_str(&raw).map_err(storage)?;
            if extract{
                value["assistant"]=json!(history_archive::assistant(conn,&tid)?);
            }Ok(Some(value))
        }
        "configuration_transfers_active" => {
            let rows=load_table_filtered_params::<Value>(conn,"governance_records","id IN (SELECT id FROM governance_records WHERE type='configuration_transfer' AND json_extract(data,'$.status') IN ('prepared','applying') ORDER BY id)",&[])?;
            Ok(Some(json!(rows)))
        }
        "workflows_for_owner" => conn.cached_row("SELECT EXISTS(SELECT 1 FROM governance_records WHERE type='workflow_instance' AND json_extract(data,'$.owner_id')=?1)",[&key.id],|r|r.get::<_,bool>(0)).map(|exists|Some(json!({"exists":exists}))).map_err(storage),
        "domain_entity_referenced" => {
            let (project, id): (String, String) = serde_json::from_str(&key.id).map_err(storage)?;
            conn.cached_row(
                "SELECT EXISTS(SELECT 1 FROM governance_records e
                    JOIN json_each(json_extract(e.data,'$.payload'),'$.relations') links
                    JOIN json_each(links.value) target
                    WHERE e.type='domain_entity' AND e.owner_project=?1 AND target.value=?2)",
                rusqlite::params![project, id], |row| row.get::<_, bool>(0),
            ).map(|exists| Some(json!({"exists":exists}))).map_err(storage)
        }
        "controller_lease_active" => {
            let (controller,epoch):(String,u64)=serde_json::from_str(&key.id).map_err(storage)?;
            conn.cached_row("SELECT EXISTS(SELECT 1 FROM orchestration_leases WHERE controller_id=?1 AND epoch=?2 AND expires_at>=CAST(unixepoch('subsec')*1000 AS INTEGER))",rusqlite::params![controller,epoch],|r|r.get::<_,bool>(0)).map(|active|Some(json!({"active":active}))).map_err(storage)
        }
        "agent_scope" => conn.cached_row("SELECT scope,json_extract(data,'$.agent_revision_id') FROM governance_records WHERE id=?1 AND type='agent_instance'",[&key.id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional().map_err(storage)?.map(|(scope,agent)|serde_json::from_str::<Value>(&scope).map(|scope|json!({"scope":scope,"agent_revision_id":agent})).map_err(storage)).transpose(),
        "context_observation_head" => {
            let (call,revision,phase):(String,u64,String)=serde_json::from_str(&key.id).map_err(storage)?;
            require(matches!(phase.as_str(),"read"|"reply"),"上下文观察阶段无效")?;
            Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='context_call_observation' AND definition_id=?1 AND json_extract(data,'$.call_version.revision')=?2 AND json_extract(data,'$.phase')=?3 ORDER BY id LIMIT 1)",&[&call,&revision,&phase])?.into_iter().next())
        }
        "controller_authority" => conn.cached_row("SELECT json_object('type',type,'scope',json(scope),'data',json_object('epoch',json_extract(data,'$.epoch'),'status',json_extract(data,'$.status'),'session_id',json_extract(data,'$.session_id'))) FROM governance_records WHERE id=?1 AND type='workflow_controller'",[&key.id],|r|r.get::<_,String>(0)).optional().map_err(storage)?.map(|s|serde_json::from_str(&s).map_err(storage)).transpose(),
        "workflow_run_authority" => conn.cached_row("SELECT json_object('scope',json(scope),'project_id',json_extract(data,'$.project_id'),'owner_id',json_extract(data,'$.owner_id'),'root_instance_id',json_extract(data,'$.root_instance_id'),'active_plan_revision_id',json_extract(data,'$.active_plan_revision_id'),'status',json_extract(data,'$.status'),'paused',json(coalesce(data->'$.paused','false')),'cancel_requested',json(coalesce(data->'$.cancel_requested','false')),'parent_execution_id',json_extract(data,'$.parent_execution_id')) FROM governance_records WHERE id=?1 AND type='workflow_instance'",[&key.id],|r|r.get::<_,String>(0)).optional().map_err(storage)?.map(|s|serde_json::from_str(&s).map_err(storage)).transpose(),
        "workflow_step_authority" => {
            let (instance,execution):(String,String)=serde_json::from_str(&key.id).map_err(storage)?;
            conn.cached_row("SELECT json_object('id',json_extract(value,'$.id'),'status',json_extract(value,'$.status'),'failure_code',json_extract(value,'$.failure.code'),'plan_revision_id',json_extract(value,'$.plan_revision_id'),'input_digest',json_extract(value,'$.input_digest'),'contract_digest',json_extract(value,'$.contract_digest'),'node_id',json_extract(value,'$.node_id'),'session_id',json_extract(value,'$.session_id'),'stop_requested',json(CASE WHEN EXISTS(SELECT 1 FROM governance_records s WHERE s.type IN ('workflow_stop','workflow_stop_reassertion') AND s.definition_id=?2 AND NOT EXISTS(SELECT 1 FROM governance_records r WHERE r.type='workflow_stop_reconciliation' AND r.definition_id=s.id AND r.immutable=1 AND json_extract(r.data,'$.issuer')='kernel_workspace_reconciliation')) THEN 'true' ELSE 'false' END)) FROM json_each((SELECT data FROM governance_records WHERE id=?1 AND type='workflow_instance'),'$.steps') WHERE json_extract(value,'$.id')=?2 LIMIT 1",rusqlite::params![instance,execution],|r|r.get::<_,String>(0)).optional().map_err(storage)?.map(|s|serde_json::from_str(&s).map_err(storage)).transpose()
        }
        "conversation_open_seed" => Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='conversation_open_intent' AND definition_id=?1 ORDER BY rowid LIMIT 1)",&[&key.id])?.into_iter().next()),
        "workspace_continuation_source" => Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workspace_continuation_checkpoint' AND definition_id=?1 AND immutable=1 ORDER BY rowid DESC LIMIT 1)",&[&key.id])?.into_iter().next()),
        "workflow_stop_history" => Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='workflow_stop' AND definition_id=?1 ORDER BY rowid LIMIT 1)",&[&key.id])?.into_iter().next()),
        "immutable_document" | "immutable_snapshot" => {
            let table = if key.kind == "immutable_document" { "documents" } else { "snapshots" };
            conn.cached_row(&format!("SELECT id FROM {table} WHERE id=?1"), [&key.id], |r| r.get::<_,String>(0)).optional().map(|v| v.map(|id| json!({"id":id}))).map_err(storage)
        }
        "conversation_capacity" => conn.cached_row("SELECT count(*) FROM turns t WHERE t.project_id=?1 AND t.status NOT IN ('queued','completed','failed','cancelled') AND EXISTS(SELECT 1 FROM executions e WHERE e.session_id=t.session_id AND e.writer_revoked=0)", [&key.id], |r| r.get::<_,u64>(0)).map(|v| Some(json!({"active":v}))).map_err(storage),
        "conversation_writers" => {
            let mut q = conn.prepare_cached("SELECT json(s.runtime_binding),json(t.code_view) FROM turns t JOIN sessions s ON s.id=t.session_id WHERE t.project_id=?1 AND t.status NOT IN ('queued','completed','failed','cancelled') AND t.code_view IS NOT NULL AND EXISTS(SELECT 1 FROM executions e WHERE e.session_id=s.id AND e.writer_revoked=0) AND EXISTS(SELECT 1 FROM governance_records g WHERE g.type='configured_execution_task' AND g.definition_id=t.id) LIMIT 2049").map_err(storage)?;
            let mut rows = q
                .query_map([&key.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(storage)?
                .map(|r| {
                    let (binding, view) = r.map_err(storage)?;
                    let binding: Value = serde_json::from_str(&binding).map_err(storage)?;
                    let view: Value = serde_json::from_str(&view).map_err(storage)?;
                    let workspace_path = devdesk_core::registered_engine_extensions()
                        .iter()
                        .find_map(|ext| ext.workspace_view_path(&view))
                        .or_else(|| view["workspace_path"].as_str().map(str::to_owned));
                    Ok(json!({
                        "runtime_binding": binding,
                        "workspace_path": workspace_path,
                    }))
                })
                .collect::<Result<Vec<_>>>()?;
            let mut fences=conn.prepare_cached("SELECT json_object('workspace_operation',id,'workspace_path',json_extract(data,'$.workspace_path')) FROM governance_records WHERE type='platform_workspace_fence' AND owner_project=?1 AND json_extract(data,'$.status')='active'").map_err(storage)?;
            rows.extend(fences.query_map([&key.id],|r|r.get::<_,String>(0)).map_err(storage)?.map(|r|serde_json::from_str::<Value>(&r.map_err(storage)?).map_err(storage)).collect::<Result<Vec<_>>>()?);
            Ok(Some(json!(rows)))
        }
        "session_protocol_exports" => conn.cached_row("SELECT EXISTS(SELECT 1 FROM governance_records w JOIN executions e ON e.id=w.definition_id WHERE w.type='worker_cleanup_work' AND json_extract(w.data,'$.session_id')=?1 AND json_extract(w.data,'$.status')='pending' AND e.protocol_artifact IS NULL AND NOT EXISTS(SELECT 1 FROM governance_records p WHERE p.type='worker_protocol_observation' AND p.definition_id=e.id AND json_extract(p.data,'$.worker_operation_id')=e.operation_id))",[&key.id],|r|Ok(Some(json!({"pending":r.get::<_,bool>(0)?})))).map_err(storage),
        "session_worker_boundary" => conn.cached_row("SELECT coalesce(max(rowid),0) FROM executions WHERE session_id=?1", [&key.id], |r| r.get::<_,u64>(0)).map(|v| Some(json!(v))).map_err(storage),
        "session_live_workers" => {
            let rows = load_table_filtered_params::<Value>(conn, "executions", "id IN (SELECT id FROM executions WHERE session_id=?1 AND writer_revoked=0 ORDER BY id LIMIT 65)", &[&key.id])?;
            require(rows.len() <= 64, "同一 Session 活跃 worker 超出安全预算")?;
            Ok(Some(json!(rows)))
        }
        "turn_pending_interactions" => {
            let rows = load_table_filtered_params::<Value>(conn, "interactions", "id IN (SELECT id FROM interactions WHERE turn_id=?1 AND status='pending' ORDER BY id)", &[&key.id])?;
            Ok(Some(json!(rows)))
        }
        "conversation_event_key" | "interaction_request" => {
            let (session, external): (String, String) = serde_json::from_str(&key.id).map_err(storage)?;
            let (table, column) = if key.kind == "conversation_event_key" {
                ("conversation_events", "deduplication_key")
            } else {
                ("interactions", "external_request")
            };
            Ok(load_table_filtered_params::<Value>(conn, table, &format!("session_id=?1 AND {column}=?2"), &[&session, &external])?.into_iter().next())
        }
        "integration_discovery_head" => Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=(SELECT id FROM governance_records WHERE type='integration_discovery' AND definition_id=?1 ORDER BY version DESC LIMIT 1)",&[&key.id])?.into_iter().next()),
        "tool_intent" => Ok(load_table_filtered_params::<Value>(conn,"governance_records","id=?1 AND type='workflow_intent'",&[&key.id])?.into_iter().next()),
        "tool_worker" => conn.cached_row("SELECT e.session_id,e.writer_revoked=0 AND NOT EXISTS(SELECT 1 FROM governance_records g WHERE g.type='worker_stop_intent' AND g.definition_id=e.id),e.kind,e.image_digest FROM executions e WHERE e.operation_id=?1",[&key.id],|r|Ok(json!({"session_id":r.get::<_,String>(0)?,"active":r.get::<_,bool>(1)?,"kind":r.get::<_,String>(2)?,"image_digest":r.get::<_,String>(3)?}))).optional().map_err(storage),
        "tool_turn" => conn.cached_row("SELECT session_id,status,cancel_requested,external_message,external_turn FROM turns WHERE id=?1",[&key.id],|r|Ok(json!({"session_id":r.get::<_,String>(0)?,"status":r.get::<_,String>(1)?,"cancel_requested":r.get::<_,bool>(2)?,"external_message":r.get::<_,Option<String>>(3)?,"external_turn":r.get::<_,Option<String>>(4)?}))).optional().map_err(storage),
        "tool_session" => Ok(None),
        "tool_workflow" => conn.cached_row("SELECT json_object('scope',json(scope),'project_id',json_extract(data,'$.project_id'),'status',json_extract(data,'$.status'),'paused',json(coalesce(data->'$.paused','false')),'cancel_requested',json(coalesce(data->'$.cancel_requested','false'))) FROM governance_records WHERE id=?1 AND type='workflow_instance'",[&key.id],|r|r.get::<_,String>(0)).optional().map_err(storage)?.map(|s|serde_json::from_str(&s).map_err(storage)).transpose(),
        "project_reservation" => conn.cached_row(
            "SELECT id,fingerprint FROM project_catalog WHERE command_id=?1",
            [&key.id],
            |row| Ok(json!({"id":row.get::<_,String>(0)?,"fingerprint":row.get::<_,String>(1)?})),
        ).optional().map_err(storage),
        "runtime_presence" => Ok(conn.cached_row("SELECT EXISTS(SELECT 1 FROM runtime_installations WHERE id=?1)",[&key.id],|row|row.get::<_,bool>(0)).map_err(storage)?.then_some(json!(true))),
        "setting" => catalog::setting(conn, &key.id),
        "source_head" => conn.cached_row(
            "SELECT reference,type,revision FROM source_definitions WHERE identity=?1 ORDER BY revision DESC LIMIT 1",
            [&key.id],
            |r| Ok(json!({"reference":r.get::<_,String>(0)?,"type":r.get::<_,String>(1)?,"revision":r.get::<_,u64>(2)?})),
        ).optional().map_err(storage),
        "source" => {
            let (identity, revision) = parse_source_reference(&key.id)?;
            conn.cached_row(
                "SELECT type,name,scope,refs,data FROM source_definitions WHERE identity=?1 AND revision=?2",
                rusqlite::params![identity,revision],
                |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?)),
            ).optional().map_err(storage)?.map(|(kind,name,scope,refs,data)| {
                serde_json::to_value(SourceDefinition {
                    r#type:kind,identity:identity.into(),revision,name,
                    scope:serde_json::from_str(&scope).map_err(storage)?,
                    refs:serde_json::from_str(&refs).map_err(storage)?,
                    data:serde_json::from_str(&data).map_err(storage)?,
                }).map_err(storage)
            }).transpose()
        }
        kind => Ok(load_table_filtered_params::<Value>(conn, table(kind)?, "id=?1", &[&key.id])?
            .into_iter().next()),
    }
}
