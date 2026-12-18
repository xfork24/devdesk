//! Source dependencies are evidence, not owners. Ancestors copied here must
//! never extend the set of live records eligible for retirement.
use super::*;

pub(super) fn freeze(conn: &Connection) -> Result<()> {
    conn.execute_batch("
        WITH RECURSIVE ancestors(id) AS (
          SELECT id FROM feature_snapshot.governance_records
            WHERE type IN ('workflow_instance','workflow_plan_revision','work_configuration')
          UNION SELECT parent.id FROM ancestors a JOIN main.governance_records g ON g.id=a.id
            JOIN main.governance_records parent ON parent.id IN (
              json_extract(g.data,'$.active_plan_revision_id'),json_extract(g.data,'$.parent_revision_id'),
              json_extract(g.data,'$.work_configuration_ref'),json_extract(g.data,'$.plan.work_configuration_ref'),
              json_extract(g.data,'$.source_configuration_ref'))
            WHERE parent.type IN ('workflow_plan_revision','work_configuration')
        )
        INSERT OR IGNORE INTO feature_snapshot.governance_records
          SELECT * FROM main.governance_records WHERE id IN (SELECT id FROM ancestors);
    ").map_err(storage)?;

    // The codec index only witnesses explicit descriptors. A plan or permission
    // selection can have implicit dependencies and therefore no index row.
    let mut pending: BTreeSet<_> = strings(
        conn,
        "
        SELECT reference FROM main.governance_source_refs
        WHERE consumer IN (SELECT id FROM feature_snapshot.governance_records)
    ",
    )?
    .into_iter()
    .collect();
    let mut query = conn.prepare("
        SELECT data FROM feature_snapshot.governance_records WHERE type IN (
          'workflow_instance','workflow_plan_revision','work_configuration',
          'workflow_controller','agent_session')
        UNION ALL
        SELECT json_object('permissions',json_extract(data,'$.request.permissions'),
          'harness_ref',json_extract(data,'$.request.runtime.harness.id'),
          'sandbox_ref',json_extract(data,'$.request.runtime.sandbox.id'))
          FROM feature_snapshot.governance_records WHERE type='platform_call'
        UNION ALL
        SELECT json_object('agent_revision_id',agent,'harness_ref',harness,'sandbox_ref',sandbox,
          'permissions',json_extract(runtime_binding,'$.permissions')) FROM feature_snapshot.sessions
    ").map_err(storage)?;
    let mut rows = query.query([]).map_err(storage)?;
    while let Some(row) = rows.next().map_err(storage)? {
        let data: Value =
            serde_json::from_str(&row.get::<_, String>(0).map_err(storage)?).map_err(storage)?;
        selection(&data, &mut pending);
        selection(&data["plan"], &mut pending);
    }

    // One indexed copy per graph level. The snapshot's unique index doubles
    // as the visited set. Only newly inserted rows contribute typed edges.
    let mut copy = conn
        .prepare(
            "
        INSERT OR IGNORE INTO feature_snapshot.source_definitions
          SELECT * FROM main.source_definitions WHERE reference IN (SELECT value FROM json_each(?1))
          RETURNING json_patch(json_object('type',type,'identity',identity,'revision',revision,
                     'name',name,'scope',json(scope),'data',json(data)),refs)
    ",
        )
        .map_err(storage)?;
    while !pending.is_empty() {
        let mut rows = copy.query([json!(pending).to_string()]).map_err(storage)?;
        pending.clear();
        while let Some(row) = rows.next().map_err(storage)? {
            let source: SourceDefinition =
                serde_json::from_str(&row.get::<_, String>(0).map_err(storage)?)
                    .map_err(storage)?;
            let record = source.into_record()?;
            if record.r#type == "project_configuration" {
                selection(&record.data, &mut pending);
            }
            pending.extend(configuration_edges(&record)?.into_iter().map(|e| e.to));
        }
    }
    Ok(())
}

// Never search literals, tool arguments, credentials, outputs or extension data.
fn selection(data: &Value, pending: &mut BTreeSet<String>) {
    if !data.is_object() {
        return;
    }
    let mut add = |id: Option<&str>| {
        if let Some(id) = id {
            pending.insert(id.to_owned());
        }
    };
    for key in [
        "source_configuration_ref",
        "workflow_ref",
        "workflow_revision_id",
        "base_workflow_ref",
        "standard_ref",
        "role_ref",
        "orchestrator_role_ref",
        "agent_revision_id",
        "harness_ref",
        "model_ref",
        "sandbox_ref",
        "harness_permission_ref",
        "sandbox_permission_ref",
    ] {
        add(data[key].as_str());
    }

    let provenance = &data["standard_provenance"];
    add(provenance["base_standard_ref"].as_str());
    for link in provenance["overrides"].as_array().into_iter().flatten() {
        add(link["source_ref"].as_str());
        add(link["replacement_ref"].as_str());
    }
    for map in [
        &data["role_agent_bindings"],
        &data["integration_bindings"],
        &provenance["source_rewrites"],
    ] {
        for (key, value) in map.as_object().into_iter().flatten() {
            add(Some(key));
            add(value.as_str());
        }
    }
    for (role, binding) in data["role_runtime_bindings"]
        .as_object()
        .into_iter()
        .flatten()
    {
        add(Some(role));
        add(binding["model_ref"].as_str());
        add(binding["harness_ref"].as_str());
    }
    for tool in data["runtime_tools"].as_array().into_iter().flatten() {
        add(tool.as_str());
    }
    for (id, _) in data["definitions"].as_object().into_iter().flatten() {
        add(Some(id));
    }

    let choice = &data["execution_selection"];
    add(choice["sandbox_ref"].as_str());
    for lock in [
        choice,
        &data["permissions"],
        &data["binding"]["permissions"],
    ]
    .into_iter()
    .chain(
        ["permission_bindings", "permission_locks"]
            .into_iter()
            .flat_map(|key| data[key].as_object().into_iter().flat_map(|m| m.values())),
    ) {
        for field in ["harness", "sandbox", "harness_choice", "sandbox_choice"] {
            let bound = &lock[field];
            add(bound["target"]["revision_id"].as_str());
            for source in [bound, &bound["selection"], &bound["binding"]] {
                add(source["binding_revision_id"].as_str());
                add(source["permission_revision_id"].as_str());
            }
        }
    }
}
