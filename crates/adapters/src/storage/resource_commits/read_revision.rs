use super::*;

// Selected-record predicates carry their source row epoch. Derive it from
// the payload already read in this same snapshot; commit-time validation uses
// the identical projection against a fresh authoritative read.
pub(super) fn revision_projection(kind: &str) -> Option<fn(Option<&Value>) -> u64> {
    match kind {
        "workflow_logical_retries" => Some(|value| {
            value.map_or(0, |facts| {
                facts["started"].as_u64().unwrap_or(0) * 2
                    + u64::from(facts["current_started"] == true)
            })
        }),
        "extension_op_by_dedup"
        | "extension_resource_by_owner"
        | "extension_operation_identity"
        | "controller_execution_review"
        | "controller_delegation_reads"
        | "controller_latest_intent"
        | "workflow_history_source"
        | "workflow_completion_source"
        | "workflow_change_for_plan"
        | "workflow_active_wait"
        | "workflow_last_outputs"
        | "workflow_snapshot_checkpoint"
        | "provider_turn_pending"
        | "workflow_reconciliation_active"
        | "workflow_reconciliation_latest"
        | "workflow_stop_source"
        | "workspace_continuation_source"
        | "workflow_stop_history"
        | "controller_owner_source"
        | "workflow_driver_root"
        | "workflow_children_source"
        | "workflow_change_pending"
        | "workflow_active_pause"
        | "controller_turn_input"
        | "platform_workspace_grant"
        | "platform_receipt"
        | "workflow_waiver"
        | "work_configuration_source"
        | "platform_observation_head"
        | "configured_session_source"
        | "controller_session_source"
        | "workflow_command_intent"
        | "session_latest_turn"
        | "workflow_dispatch_source"
        | "permission_transition"
        | "conversation_open_seed"
        | "context_observation_head" => {
            Some(|value| value.and_then(|v| v["revision"].as_u64()).unwrap_or(0))
        }
        _ => None,
    }
}

pub(super) fn snapshot(conn: &Connection, key: &ResourceKey) -> Result<ResourceSnapshot> {
    let mut value = value(conn, key)?;
    if matches!(
        key.kind.as_str(),
        "workflow_step"
            | "workflow_step_replace"
            | "workflow_step_restore"
            | "workflow_step_create"
            | "workflow_header"
    ) && let Some(value) = value.as_mut()
    {
        payload_store::restore_step(conn, value)?;
    }
    Ok(ResourceSnapshot {
        resource: key.clone(),
        revision: if key.kind == "workflow_confirmations" {
            // value() refuses more than 64 rows rather than truncating.
            // Commit-time verification can still use the direct count.
            value
                .as_ref()
                .and_then(Value::as_array)
                .map_or(0, |rows| rows.len() as u64)
        } else if let Some(project) = revision_projection(&key.kind) {
            project(value.as_ref())
        } else {
            current_revision(conn, key)?
        },
        value,
    })
}

pub(super) fn current_revision(conn: &Connection, key: &ResourceKey) -> Result<u64> {
    key.validate()?;
    if key.kind == "extension_state" {
        extension_state::identity(key)?;
    }
    if key.kind == "extension_project_status" {
        let (extension, project, _, _, namespace): (String, String, String, String, String) =
            extension_ledger::decode_key(key)?;
        let ledger = current_revision(
            conn,
            &ResourceKey::new(
                "extension_project_summary",
                json!([extension, project]).to_string(),
            ),
        )?;
        let platform = current_revision(
            conn,
            &ResourceKey::new(
                "platform_call_namespace",
                json!([project, namespace]).to_string(),
            ),
        )?;
        return ledger
            .checked_add(platform)
            .ok_or_else(|| err("storage", "扩展版本超出范围"));
    }
    if let Some(summary) = extension_ledger::summary_key(key)? {
        return current_revision(conn, &summary);
    }
    if let Some(project) = revision_projection(&key.kind) {
        return Ok(project(value(conn, key)?.as_ref()));
    }
    if key.kind == "selected_record" {
        let (kind, id, selected): (String, String, String) =
            serde_json::from_str(&key.id).map_err(storage)?;
        require(kind != "selected_record", "选择见证不能递归")?;
        let original = ResourceKey::new(kind, id);
        return if value(conn, &original)?.is_some_and(|v| v["id"] == selected) {
            current_revision(conn, &original)
        } else {
            Ok(0)
        };
    }
    if key.kind == "catalog_clock" {
        require(key.id == "configuration", "无效配置快照条件")?;
        return configuration_cache::revision(conn);
    }
    if matches!(
        key.kind.as_str(),
        "extension_unprovisioned_owner_page"
            | "extension_operation_page"
            | "extension_resource_page"
            | "controller_dialogue_event"
            | "controller_calls_before"
            | "controller_interaction_page"
            | "controller_rejected_reviews"
            | "execution_task_after"
            | "stuck_managers"
            | "workflow_inspection_observations"
            | "workflow_tree_status"
            | "workflow_open_members"
    ) {
        return Ok(0);
    }

    // Segment records are append-only with monotone per-record revisions. Witness
    // creation, suspension and consumption even when the step itself hasn't changed.
    if key.kind == "workflow_delegated_nodes" {
        let parts: Value = serde_json::from_str(&key.id).map_err(storage)?;
        return conn.cached_row("SELECT coalesce(sum(revision),0) FROM governance_records WHERE type='workflow_segment' AND definition_id=?1", [&parts[0].as_str().unwrap_or_default()], |r|r.get(0)).map_err(storage);
    }
    // These rows are only ever added. Their number is the same with and without the merged views
    // of the archive, which give the rows of the project other row numbers than its own table.
    if key.kind == "controller_material_sources" {
        let (controller, epoch, session): (String, u64, String) =
            serde_json::from_str(&key.id).map_err(storage)?;
        return conn.cached_row("SELECT count(*) FROM governance_records WHERE type='controller_tool_call' AND definition_id=?1 AND json_extract(data,'$.epoch')=?2 AND json_extract(data,'$.session_id')=?3 AND json_extract(data,'$.method')='workflow.outputs.read' AND json_extract(data,'$.status')='succeeded'",rusqlite::params![controller,epoch,session],|r|r.get(0)).map_err(storage);
    }
    if key.kind == "workflow_material_inputs" {
        return conn.cached_row("SELECT count(*) FROM governance_records WHERE type='workflow_material_input' AND definition_id=?1",[&key.id],|r|r.get(0)).map_err(storage);
    }
    if key.kind == "controller_pending_inputs" {
        return current_revision(
            conn,
            &ResourceKey::new("collection", format!("controller-inputs:{}", key.id)),
        );
    }
    if key.kind == "controller_user_inputs" {
        let (controller, since): (String, u64) = serde_json::from_str(&key.id).map_err(storage)?;
        return conn
            .cached_row(
                "SELECT count(*) FROM governance_records WHERE type='controller_input' AND definition_id=?1 AND created_at>?2",
                rusqlite::params![controller, since as i64],
                |r| r.get(0),
            )
            .map_err(storage);
    }
    if matches!(
        key.kind.as_str(),
        "workflow_root_event" | "workflow_root_decisions"
    ) {
        return Ok(
            value(conn, &ResourceKey::new("workflow_root_event", &key.id))?
                .and_then(|v| v["cursor"].as_u64())
                .unwrap_or(0),
        );
    }
    if matches!(
        key.kind.as_str(),
        "workflow_step_decisions" | "workflow_step_rejected_decision"
    ) {
        let owner = value(conn, &ResourceKey::new("workflow_execution_owner", &key.id))?
            .ok_or_else(|| err("not_found", "原决定执行缺失"))?;
        let instance = value(
            conn,
            &ResourceKey::new(
                "workflow_run_authority",
                owner["instance_id"].as_str().unwrap_or(""),
            ),
        )?
        .ok_or_else(|| err("not_found", "原决定根缺失"))?;
        return current_revision(
            conn,
            &ResourceKey::new(
                "workflow_root_decisions",
                instance["root_instance_id"].as_str().unwrap_or(""),
            ),
        );
    }
    if key.kind == "workflow_plan_decisions" {
        let (instance, _): (String, String) = serde_json::from_str(&key.id).map_err(storage)?;
        let run = value(conn, &ResourceKey::new("workflow_run_authority", instance))?
            .ok_or_else(|| err("not_found", "原决定根缺失"))?;
        return current_revision(
            conn,
            &ResourceKey::new(
                "workflow_root_decisions",
                run["root_instance_id"].as_str().unwrap_or(""),
            ),
        );
    }
    if key.kind == "controller_runtime_events" {
        return Ok(value(conn, key)?
            .and_then(|v| v["head"].as_u64())
            .unwrap_or(0));
    }
    if key.kind == "workflow_members" {
        let (root, _, _): (String, String, u64) = serde_json::from_str(&key.id).map_err(storage)?;
        return current_revision(
            conn,
            &ResourceKey::new("collection", format!("workflow-capacity:{root}")),
        );
    }
    if key.kind == "workflow_tree_waits" {
        let (root, _, _): (String, String, u64) = serde_json::from_str(&key.id).map_err(storage)?;
        return current_revision(
            conn,
            &ResourceKey::new("collection", format!("workflow-tree-waits:{root}")),
        );
    }

    if matches!(
        key.kind.as_str(),
        "workflow_turn_observation" | "turn_status_reason"
    ) {
        return conn
            .cached_row(
                "SELECT coalesce(max(sequence),0) FROM conversation_events WHERE turn_id=?1",
                [&key.id],
                |r| r.get(0),
            )
            .map_err(storage);
    }
    if matches!(
        key.kind.as_str(),
        "workflow_pause_intervals" | "workflow_wait_intervals"
    ) {
        let (owner, _): (String, u64) = serde_json::from_str(&key.id).map_err(storage)?;
        let prefix = if key.kind == "workflow_pause_intervals" {
            "workflow-pauses"
        } else {
            "workflow-waits"
        };
        return current_revision(
            conn,
            &ResourceKey::new("collection", format!("{prefix}:{owner}")),
        );
    }
    if matches!(
        key.kind.as_str(),
        "workflow_publication_repair_count" | "workflow_rust_retries"
    ) {
        return Ok(value(conn, key)?
            .and_then(|v| v["count"].as_u64())
            .unwrap_or(0));
    }
    if matches!(
        key.kind.as_str(),
        "work_archive"
            | "workflow_repair_history"
            | "workflow_signed_decisions"
            | "workflow_session_rounds"
            | "workflow_round_messages"
            | "workflow_operation_attempts"
    ) {
        let digest = configuration_hash(&value(conn, key)?);
        return u64::from_str_radix(&digest[..15], 16).map_err(storage);
    }

    if key.kind == "session_active_turns" {
        return current_revision(conn, &ResourceKey::new("session_input_state", &key.id));
    }
    if key.kind == "workflow_capacity" {
        let (_, root): (String, String) = serde_json::from_str(&key.id).map_err(storage)?;
        return current_revision(
            conn,
            &ResourceKey::new("collection", format!("workflow-capacity:{root}")),
        );
    }

    if matches!(
        key.kind.as_str(),
        "step_platform_calls" | "step_platform_effects" | "retry_draft_lint_calls"
    ) {
        return current_revision(
            conn,
            &ResourceKey::new("collection", format!("platforms:{}", key.id)),
        );
    }
    if matches!(
        key.kind.as_str(),
        "workflow_governed" | "workflow_governed_owner"
    ) {
        return Ok(u64::from(
            value(conn, key)?.is_some_and(|v| v["governed"] == true),
        ));
    }
    if matches!(
        key.kind.as_str(),
        "workflow_active_owner"
            | "workflow_any_active_owner"
            | "domain_project_busy"
            | "domain_project_running_workflow"
    ) {
        return Ok(u64::from(
            value(conn, key)?.is_some_and(|v| v["active"] == true),
        ));
    }
    if matches!(
        key.kind.as_str(),
        "driver_lease_active" | "segment_lease_active"
    ) {
        return Ok(u64::from(
            value(conn, key)?.is_some_and(|v| v["active"] == true),
        ));
    }

    if key.kind == "workflow_execution_owner" {
        return Ok(u64::from(value(conn, key)?.is_some()));
    }
    if key.kind == "controller_turn_calls" {
        return conn.cached_row("SELECT count(*) FROM governance_records WHERE type='controller_tool_call' AND json_extract(data,'$.turn_id')=?1",[&key.id],|r|r.get(0)).map_err(storage);
    }
    if key.kind == "workflow_confirmations" {
        return conn.cached_row("SELECT count(*) FROM governance_records WHERE type='workflow_confirmation' AND definition_id=?1",[&key.id],|r|r.get(0)).map_err(storage);
    }

    if key.kind == "extension_owner_eligible" {
        return Ok(u64::from(
            value(conn, key)?.is_some_and(|v| v["eligible"] == true),
        ));
    }
    if key.kind == "domain_entity_snapshot" {
        return crate::store_changes::cursor(conn);
    }
    if key.kind == "project_live" {
        return Ok(u64::from(
            value(conn, key)?.is_some_and(|v| v["live"] == true),
        ));
    }
    if key.kind == "session_formal" {
        return Ok(u64::from(
            value(conn, key)?.is_some_and(|v| v["formal"] == true),
        ));
    }
    if key.kind == "conversation_client" {
        let (session, client): (String, String) = serde_json::from_str(&key.id).map_err(storage)?;
        return conn
            .cached_row(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE session_id=?1 AND client_message_id=?2)",
                rusqlite::params![session, client],
                |r| r.get(0),
            )
            .map_err(storage);
    }
    if key.kind == "discussion_live_turn" {
        return Ok(u64::from(value(conn, key)?.is_some_and(|v| v == true)));
    }
    if key.kind == "session_input_state" {
        let flags = value(conn, key)?.ok_or_else(|| err("storage", "会话输入谓词缺失"))?;
        return Ok(u64::from(flags["active"] == true)
            + 2 * u64::from(flags["permission_switch_pending"] == true)
            + 4 * u64::from(flags["configured"] == true)
            + 8 * u64::from(flags["controller"] == true));
    }
    if key.kind == "session_open_candidate" {
        let (owner, identity, instance, _): (String, String, String, String) =
            serde_json::from_str(&key.id).map_err(storage)?;
        let family = json!([owner, identity, instance]).to_string();
        return conn.cached_row("SELECT revision FROM resource_versions WHERE kind='session_family' AND resource_id=?1",[&family],|r|r.get(0)).optional().map(|v|v.unwrap_or(0)).map_err(storage);
    }
    if key.kind == "owner_context" {
        return conn
            .cached_row(
                "SELECT revision FROM contexts WHERE owner_id=?1 ORDER BY rowid LIMIT 1",
                [&key.id],
                |r| r.get(0),
            )
            .optional()
            .map(|v| v.unwrap_or(0))
            .map_err(storage);
    }
    if key.kind == "owner_materials" {
        let owner: MaterialOwner = serde_json::from_str(&key.id).map_err(storage)?;
        let (predicate, args) = owner_documents(&owner);
        return conn
            .cached_row(
                &format!("SELECT count(*) FROM documents WHERE {predicate}"),
                rusqlite::params_from_iter(args),
                |r| r.get(0),
            )
            .map_err(storage);
    }
    if key.kind == "proposal_turn" {
        let (tid, _): (String, bool) = serde_json::from_str(&key.id).map_err(storage)?;
        return current_revision(conn, &ResourceKey::new("turn", tid));
    }
    if matches!(
        key.kind.as_str(),
        "document_ownership" | "workflow_output_scope"
    ) {
        return Ok(u64::from(value(conn, key)?.is_some()));
    }
    if matches!(
        key.kind.as_str(),
        "document_successor" | "proposal_successor"
    ) {
        return Ok(u64::from(
            value(conn, key)?.is_some_and(|v| v["exists"] == true),
        ));
    }
    if key.kind == "configuration_transfers_active" {
        require(key.id == "configuration", "无效跨库发布谓词")?;
        return current_revision(
            conn,
            &ResourceKey::new("collection", "configuration-transfers"),
        );
    }
    if matches!(
        key.kind.as_str(),
        "workflows_for_owner" | "domain_entity_referenced"
    ) {
        return Ok(u64::from(
            value(conn, key)?.is_some_and(|v| v["exists"] == true),
        ));
    }
    if key.kind == "controller_inspection_receipt" {
        return Ok(u64::from(value(conn, key)?.is_some()));
    }
    if key.kind == "controller_lease_active" {
        return Ok(u64::from(
            value(conn, key)?.is_some_and(|v| v["active"] == true),
        ));
    }

    if key.kind == "agent_scope" {
        return Ok(u64::from(value(conn, key)?.is_some()));
    }
    if matches!(
        key.kind.as_str(),
        "workflow_step_replace"
            | "workflow_step_restore"
            | "workflow_step_delete"
            | "workflow_step_create"
    ) {
        return current_revision(conn, &ResourceKey::new("workflow_step", &key.id));
    }
    if matches!(
        key.kind.as_str(),
        "controller_authority"
            | "workflow_run_authority"
            | "workflow_step_authority"
            | "workflow_step"
            | "workflow_header"
    ) {
        return conn
            .cached_row(
                "SELECT revision FROM resource_versions WHERE kind=?1 AND resource_id=?2",
                rusqlite::params![key.kind, key.id],
                |r| r.get(0),
            )
            .optional()
            .map(|v| v.unwrap_or(0))
            .map_err(storage);
    }
    if matches!(
        key.kind.as_str(),
        "immutable_document" | "immutable_snapshot"
    ) {
        return Ok(u64::from(value(conn, key)?.is_some()));
    }
    if matches!(
        key.kind.as_str(),
        "conversation_capacity" | "conversation_writers"
    ) {
        return current_revision(
            conn,
            &ResourceKey::new("collection", format!("conversation-capacity:{}", key.id)),
        );
    }
    if key.kind == "turn_pending_interactions" {
        return current_revision(
            conn,
            &ResourceKey::new("collection", format!("interactions:{}", key.id)),
        );
    }
    if key.kind == "session_protocol_exports" {
        return Ok(u64::from(
            value(conn, key)?.is_some_and(|v| v["pending"] == true),
        ));
    }
    if matches!(
        key.kind.as_str(),
        "session_live_workers" | "session_worker_boundary"
    ) {
        return current_revision(
            conn,
            &ResourceKey::new("collection", format!("workers:{}", key.id)),
        );
    }
    if matches!(
        key.kind.as_str(),
        "conversation_event_key" | "interaction_request"
    ) {
        return Ok(value(conn, key)?.map_or(0, |v| {
            if key.kind == "interaction_request" {
                v["revision"].as_u64().unwrap_or(0)
            } else {
                1
            }
        }));
    }
    // These read-only predicates track native facts even while their creation
    // families still use legacy insertion. They can never be written as rows.
    if key.kind == "integration_discovery_head" {
        return conn.cached_row("SELECT version FROM governance_records WHERE type='integration_discovery' AND definition_id=?1 ORDER BY version DESC LIMIT 1",[&key.id],|r|r.get(0)).optional().map(|v|v.unwrap_or(0)).map_err(storage);
    }
    if key.kind == "tool_worker" {
        return conn.cached_row("SELECT EXISTS(SELECT 1 FROM executions e WHERE e.operation_id=?1 AND e.writer_revoked=0 AND NOT EXISTS(SELECT 1 FROM governance_records g WHERE g.type='worker_stop_intent' AND g.definition_id=e.id))",[&key.id],|r|r.get(0)).map_err(storage);
    }
    if matches!(key.kind.as_str(), "tool_workflow" | "tool_intent") {
        return conn
            .cached_row(
                "SELECT revision FROM governance_records WHERE type=?1 AND id=?2",
                rusqlite::params![
                    if key.kind == "tool_workflow" {
                        "workflow_instance"
                    } else {
                        "workflow_intent"
                    },
                    key.id
                ],
                |r| r.get(0),
            )
            .optional()
            .map(|v| v.unwrap_or(0))
            .map_err(storage);
    }
    if matches!(
        key.kind.as_str(),
        "tool_turn"
            | "tool_session"
            | "turn"
            | "session"
            | "interaction"
            | "governance"
            | "project"
            | "context"
            | "proposal"
    ) {
        let table = match key.kind.as_str() {
            "tool_turn" | "turn" => "turns",
            "interaction" => "interactions",
            "governance" => "governance_records",
            "project" => "projects",
            "context" => "contexts",
            "proposal" => "proposals",
            _ => "sessions",
        };
        return conn
            .cached_row(
                &format!("SELECT revision FROM {table} WHERE id=?1"),
                [&key.id],
                |r| r.get(0),
            )
            .optional()
            .map(|v| v.unwrap_or(0))
            .map_err(storage);
    }
    if key.kind == "project_reservation" {
        return conn
            .cached_row(
                "SELECT EXISTS(SELECT 1 FROM project_catalog WHERE command_id=?1)",
                [&key.id],
                |row| row.get(0),
            )
            .map_err(storage);
    }
    if key.kind == "runtime_presence" {
        return conn
            .cached_row(
                "SELECT EXISTS(SELECT 1 FROM runtime_installations WHERE id=?1)",
                [&key.id],
                |row| row.get(0),
            )
            .map_err(storage);
    }
    if let Some(revision) = conn
        .cached_row(
            "SELECT revision FROM resource_versions WHERE kind=?1 AND resource_id=?2",
            rusqlite::params![key.kind, key.id],
            |r| r.get::<_, u64>(0),
        )
        .optional()
        .map_err(storage)?
    {
        return Ok(revision);
    }
    let revision = match key.kind.as_str() {
        "collection" | "event_entry" | "configuration_reset" | "extension_state"
        | "extension_operation" | "extension_resource" | "extension_project_summary" | "platform_call_namespace" => return Ok(0),
        "setting" => conn.cached_row("SELECT 1 FROM settings WHERE key=?1",[&key.id],|r|r.get::<_,u64>(0)).optional(),
        "source_head" => conn.cached_row("SELECT revision FROM source_definitions WHERE identity=?1 ORDER BY revision DESC LIMIT 1",[&key.id],|r|r.get::<_,u64>(0)).optional(),
        "source" => conn.cached_row("SELECT 1 FROM source_definitions WHERE reference=?1",[&key.id],|r|r.get::<_,u64>(0)).optional(),
        kind => {
            let expression = if matches!(kind,"project"|"context"|"turn"|"interaction"|"proposal"|"governance") { "revision" } else { "1" };
            conn.cached_row(&format!("SELECT {expression} FROM {} WHERE id=?1",table(kind)?),[&key.id],|r|r.get::<_,u64>(0)).optional()
        }
    }.map_err(sqlite_error)?;
    Ok(revision.unwrap_or(0))
}
