//! An immutable prefix of the redo log over one pinned SQLite read snapshot.
//! All shadow tables live in TEMP and are rolled back with the reader lease.
//! No other connection sees them. The underlying database is opened read-only. That is what keeps
//! readers from writing: switching `query_only` off and on for the TEMP rows would make SQLite
//! compile every cached statement of the connection again.
use super::*;
#[derive(Clone, Copy)]
pub(crate) enum Scope<'a> {
    All,
    Rows(&'a BTreeSet<String>),
    Tree(&'a str),
    Directory,
    Scheduling,
    Progress(&'a str),
    Instance(&'a str),
    History,
    Decisions,
    Tail(u64, usize),
    Witness(&'a BTreeSet<ResourceKey>),
}
impl Owners {
    pub(crate) fn snapshot(&self, c: &Connection, scope: Scope<'_>) -> Result<()> {
        let _span = performance::Span::new("owner.snapshot");
        // Capture before pinning. The durable high water mark can only move
        // forward, so a concurrent publisher cannot discard a required entry.
        let (mut pending, prefix) = {
            let state = self.state.lock().map_err(storage)?;
            healthy(&state)?;
            let prefix = state
                .pending
                .iter()
                .take_while(|(_, v)| v.is_some())
                .map(|(k, _)| *k)
                .last()
                .unwrap_or(0);
            (
                state
                    .pending
                    .values()
                    .flatten()
                    .cloned()
                    .collect::<Vec<_>>(),
                prefix,
            )
        };
        let events_only = matches!(scope, Scope::History | Scope::Tail(..) | Scope::Decisions);
        if pending.is_empty() && events_only {
            return Ok(());
        }
        let _view = performance::Span::new("owner.view_schema");
        let headers_only = matches!(
            scope,
            Scope::Directory | Scope::Progress(_) | Scope::Scheduling
        );
        let overlay = if events_only || headers_only {
            Overlay::Rebuilt
        } else {
            install_views(c)?
        };
        drop(_view);
        c.execute_batch("BEGIN").map_err(storage)?;
        let high = c
            .cached_row("SELECT coalesce(max(id),0) FROM main.events", [], |r| {
                r.get::<_, u64>(0)
            })
            .map_err(storage)?;
        pending.retain(|e| e.cursor() > high);
        let selected = if let Scope::Instance(id) | Scope::Progress(id) = scope {
            Some(id)
        } else {
            None
        };
        let summary = matches!(
            scope,
            Scope::Directory | Scope::Progress(_) | Scope::Scheduling
        );
        let tree = if let Scope::Tree(id) = scope {
            Some(c.prepare_cached("SELECT i.id FROM main.governance_records i JOIN main.governance_records r ON r.id=?1 AND r.type='workflow_instance' AND r.owner_project=i.owner_project WHERE i.type='workflow_instance' AND coalesce(i.data->>'$.root_instance_id',i.id)=coalesce(r.data->>'$.root_instance_id',r.id)").map_err(storage)?.query_map([id],|r|r.get::<_,String>(0)).map_err(storage)?.collect::<rusqlite::Result<BTreeSet<_>>>().map_err(storage)?)
        } else {
            None
        };
        let mut patches = if events_only
            || summary
            || matches!(scope,Scope::Witness(keys) if !keys.iter().any(|k|k.kind.starts_with("workflow")|| k.kind=="governance" && !k.id.starts_with("domain-entity:")))
        {
            projection::Patches::new()
        } else {
            if let Some(tree) = match scope {
                Scope::Rows(keys) => Some(keys),
                _ => tree.as_ref(),
            } {
                let mut rows = projection::Patches::new();
                for id in tree {
                    rows.extend(projection::patches(c, Some(id))?)
                }
                rows
            } else {
                projection::patches(c, selected)?
            }
        };
        if pending.is_empty() && patches.is_empty() {
            c.execute_batch("ROLLBACK").map_err(storage)?;
            return Ok(());
        }
        (|| {
            let _overlay = performance::Span::new("owner.view_rows");
            let mut mounted = BTreeSet::new();
            let mut remaining = if let Scope::Tail(_, limit) = scope {
                limit
            } else {
                usize::MAX
            };
            for e in &pending {
                if remaining == 0 {
                    break;
                }
                if let Scope::Rows(ids) = scope
                    && !matches!(&e.owner,Owner::Workflow(id) if ids.contains(id))
                    && !e
                        .request
                        .changes
                        .iter()
                        .any(|v| v.resource.kind == "governance" && ids.contains(&v.resource.id))
                {
                    continue;
                }
                if !matches!(scope, Scope::Witness(_) | Scope::Rows(_))
                    && (e.cursor() <= prefix || matches!(scope, Scope::History))
                {
                    mount(c, &mut mounted, "events", "id")?;
                    for (id, target, kind, detail, time) in &e.delta.events {
                        if let Scope::Tail(after, _) = scope
                            && (*id <= after || remaining == 0)
                        {
                            continue;
                        }
                        remaining -= 1;
                        c.prepare_cached("INSERT INTO delta_events VALUES(?1,?1,?2,?3,?4,?5)")
                            .map_err(storage)?
                            .execute(params![id, target, kind, detail, time])
                            .map_err(storage)?;
                    }
                }
                if events_only {
                    continue;
                }
                if let Some(tree) = &tree
                    && let Owner::Workflow(id) = &e.owner
                    && !tree.contains(id)
                {
                    continue;
                }
                if selected.is_some_and(|id| !matches!(&e.owner,Owner::Workflow(i) if i==id)) {
                    continue;
                }
                if let Scope::Witness(keys) = scope
                    && route::writes(&e.request, &e.owner).is_disjoint(keys)
                {
                    continue;
                }
                if let Some(d) = &e.delta.step {
                    mount(c, &mut mounted, "owner_rollup", "instance")?;
                    c.execute(
                        "INSERT OR REPLACE INTO delta_owner_rollup VALUES(0,?,?,?)",
                        params![d.instance, d.revision, d.counts],
                    )
                    .map_err(storage)?;
                    if summary {
                        if matches!(scope, Scope::Progress(_) | Scope::Scheduling) {
                            mount(
                                c,
                                &mut mounted,
                                "workflow_display_steps",
                                "instance_id,execution_id",
                            )?;
                            c.execute("INSERT OR REPLACE INTO delta_workflow_display_steps VALUES(0,?1,?2->>'$.id',?2,?3)",params![d.instance,d.display,e.receipt.versions.iter().find(|v|v.resource.kind=="workflow_step").unwrap().revision]).map_err(storage)?;
                        }
                        continue;
                    }
                } else if summary {
                    if let Scope::Directory = scope {
                        mount(c, &mut mounted, "contexts", "id")?;
                        for v in &e.receipt.versions {
                            if v.resource.kind == "context" {
                                c.execute("INSERT OR REPLACE INTO delta_contexts SELECT rowid,id,owner_id,'',?2 FROM base_contexts WHERE id=?1",params![v.resource.id,v.revision]).map_err(storage)?;
                            }
                        }
                    }
                    continue;
                }
                merge(c, &mut mounted, &mut patches, e)?;
            }
            for (id, steps) in patches {
                let item = self.resolved(c, &id, steps)?;
                let (data, revision, digest) = (&item.data, item.revision, &item.digest);
                if !mounted.contains("governance_records") {
                    match overlay {
                        Overlay::Joined => {
                            c.prepare_cached("INSERT INTO owner_current VALUES(?,?,?,?,?)")
                                .map_err(storage)?
                                .execute(params![id, data, revision, digest, item.base])
                                .map_err(storage)?;
                            continue;
                        }
                        Overlay::Live => {
                            // The header first: both read the stored row, not the one laid over it.
                            c.prepare_cached("INSERT INTO temp.live_workflow_display_headers SELECT rowid,instance_id,json_set(record,'$.revision',?2,'$.content_hash',CASE WHEN record->>'$.content_hash'=?4 THEN ?3 ELSE '' END) FROM workflow_display_headers WHERE instance_id=?1")
                                .map_err(storage)?
                                .execute(params![id, revision, digest, item.base])
                                .map_err(storage)?;
                            let laid = c.prepare_cached("INSERT INTO temp.live_governance_records SELECT rowid,id,type,definition_id,scope,owner_project,name,version,supersedes,?2,refs,?3,immutable,?4,created_at FROM governance_records WHERE id=?1")
                                .map_err(storage)?
                                .execute(params![id, digest, data, revision])
                                .map_err(storage)?;
                            require(laid == 1, "实例头缺失")?;
                            continue;
                        }
                        Overlay::Rebuilt => {}
                    }
                }
                mount(c, &mut mounted, "governance_records", "id")?;
                let n=c.execute("INSERT OR REPLACE INTO delta_governance_records SELECT rowid,id,type,definition_id,scope,owner_project,name,version,supersedes,?2,refs,?3,immutable,?4,created_at FROM base_governance_records WHERE id=?1",params![id,digest,data,revision]).map_err(storage)?;
                require(n == 1, "实例头缺失")?;
                mount(c, &mut mounted, "workflow_display_headers", "instance_id")?;
                c.execute("INSERT INTO delta_workflow_display_headers SELECT rowid,instance_id,json_set(record,'$.revision',?2,'$.content_hash',CASE WHEN record->>'$.content_hash'=(SELECT content_hash FROM main.governance_records WHERE id=?1) THEN ?3 ELSE '' END) FROM base_workflow_display_headers WHERE instance_id=?1",params![id,revision,digest]).map_err(storage)?;
            }
            Ok(())
        })()
    }
}
// Names and primary keys are constants below. Prior TEMP views come from
// install_views or the trusted hot + archive union on this lease.
fn mount(
    c: &Connection,
    seen: &mut BTreeSet<&'static str>,
    table: &'static str,
    pk: &str,
) -> Result<()> {
    if !seen.insert(table) {
        return Ok(());
    }
    let prior: Option<String> = c
        .cached_row(
            "SELECT sql FROM sqlite_temp_master WHERE type='view' AND name=?",
            [table],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)?;
    let source = if let Some(view) = prior {
        // Match the DDL header, not a column alias in the SELECT list.
        let select = view
            .strip_prefix(&format!("CREATE VIEW {table} AS"))
            .map(str::trim_start)
            .filter(|sql| sql.starts_with("SELECT "))
            .ok_or_else(|| err("storage", "读取视图定义不符"))?;
        c.execute_batch(&format!("DROP VIEW temp.{table}"))
            .map_err(storage)?;
        select.into()
    } else {
        let row = if table == "resource_versions" {
            "0"
        } else {
            "rowid"
        };
        format!("SELECT {row} AS rowid,* FROM main.{table}")
    };
    let filter = if table == "events" {
        String::new()
    } else {
        let keys = pk
            .split(',')
            .map(|k| format!("m.{k}=d.{k}"))
            .collect::<Vec<_>>()
            .join(" AND ");
        format!("WHERE NOT EXISTS (SELECT 1 FROM delta_{table} d WHERE {keys})")
    };
    c.execute_batch(&format!("CREATE TEMP VIEW base_{table} AS {source};
       CREATE TEMP TABLE delta_{table} AS SELECT * FROM base_{table} LIMIT 0;
       CREATE UNIQUE INDEX temp.pk_{table} ON delta_{table}({pk});
       CREATE TEMP VIEW {table} AS SELECT * FROM base_{table} m {filter} UNION ALL SELECT * FROM delta_{table}")).map_err(storage)
}
fn merge(
    c: &Connection,
    mounted: &mut BTreeSet<&'static str>,
    patches: &mut projection::Patches,
    e: &Entry,
) -> Result<()> {
    mount(c, mounted, "resource_versions", "kind,resource_id")?;
    for (change, version) in e.request.changes.iter().zip(&e.receipt.versions) {
        let k = &change.resource;
        let v = &change.value;
        c.execute(
            "INSERT OR REPLACE INTO delta_resource_versions VALUES(0,?,?,?)",
            params![k.kind, k.id, version.revision],
        )
        .map_err(storage)?;
        match k.kind.as_str() {
            "context" => {
                mount(c, mounted, "contexts", "id")?;
                c.execute("INSERT OR REPLACE INTO delta_contexts SELECT rowid,id,owner_id,?2,?3 FROM base_contexts WHERE id=?1",params![k.id,v["content"].as_str(),version.revision]).map_err(storage)?;
            }
            "governance" => {
                mount(c, mounted, "governance_records", "id")?;
                let body = v.to_string();
                c.execute("INSERT OR REPLACE INTO delta_governance_records SELECT coalesce((SELECT rowid FROM governance_records WHERE id=?2),(SELECT coalesce(max(rowid),0)+1 FROM governance_records)),?2,?1->>'$.type',?1->>'$.definition_id',?1->'$.scope',CASE WHEN substr(?1->>'$.scope',1,8)='project:' THEN substr(?1->>'$.scope',9) END,?1->>'$.name',?1->>'$.version',?1->>'$.supersedes',?1->>'$.content_hash',?1->'$.refs',?1->'$.data',?1->>'$.immutable',?1->>'$.revision',?1->>'$.created_at'",params![body,k.id]).map_err(storage)?;
            }
            "workflow_step" => {
                let d = e
                    .delta
                    .step
                    .as_ref()
                    .ok_or_else(|| err("storage", "缺少步骤投影"))?;
                patches
                    .entry(d.instance.clone())
                    .or_default()
                    .insert(d.ordinal, (d.revision, d.body.clone()));
                c.execute("INSERT OR REPLACE INTO delta_resource_versions VALUES(0,'workflow_step_authority',?,?)",params![k.id,d.authority]).map_err(storage)?;
                if d.status_changed {
                    c.execute("INSERT OR REPLACE INTO delta_resource_versions SELECT 0,'collection',k,coalesce((SELECT revision FROM resource_versions WHERE kind='collection' AND resource_id=k),0)+1 FROM (SELECT 'workflow-capacity:'||(data->>'$.root_instance_id') k FROM main.governance_records WHERE id=?)",[&d.instance]).map_err(storage)?;
                }
                mount(
                    c,
                    mounted,
                    "workflow_display_steps",
                    "instance_id,execution_id",
                )?;
                c.execute(
                    "INSERT OR REPLACE INTO delta_workflow_display_steps VALUES(0,?,?,?,?)",
                    params![d.instance, v["id"].as_str(), d.display, version.revision],
                )
                .map_err(storage)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// How the current state of workflows with running steps gets into the views of a reader.
#[derive(Clone, Copy)]
enum Overlay {
    /// Joined to the stored rows from `owner_current`.
    Joined,
    /// A part of the views that also show archived work, see `feature_projection`.
    Live,
    /// The views are made for this read alone.
    Rebuilt,
}

// Keep the shape of the two hot queries stable on pooled readers. Only the
// empty TEMP schema survives check-in. The inserted rows are rolled back,
// even for early returns.
fn install_views(c: &Connection) -> Result<Overlay> {
    let (joined, live, other): (bool, bool, bool) = c
        .cached_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name='owner_current'),
                EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name='live_governance_records'),
                EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name='governance_records')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(storage)?;
    match (joined, live, other) {
        (true, ..) => return Ok(Overlay::Joined),
        (_, true, _) => return Ok(Overlay::Live),
        (_, _, true) => return Ok(Overlay::Rebuilt),
        _ => {}
    }
    c.execute_batch("
        SAVEPOINT install_reader;
        CREATE TEMP TABLE owner_current(instance TEXT PRIMARY KEY,data TEXT,revision INTEGER,digest TEXT,base TEXT) WITHOUT ROWID;
        CREATE TEMP VIEW governance_records AS
          SELECT m.rowid AS rowid,m.id,m.type,m.definition_id,m.scope,m.owner_project,m.name,m.version,m.supersedes,
            coalesce(d.digest,m.content_hash) AS content_hash,m.refs,coalesce(d.data,m.data) AS data,m.immutable,
            coalesce(d.revision,m.revision) AS revision,m.created_at
          FROM main.governance_records m LEFT JOIN owner_current d ON d.instance=m.id;
        CREATE TEMP VIEW workflow_display_headers AS
          SELECT h.rowid AS rowid,h.instance_id,
            CASE WHEN d.instance IS NULL THEN h.record
                 ELSE json_set(h.record,'$.revision',d.revision,'$.content_hash',
                      CASE WHEN h.record->>'$.content_hash'=d.base THEN d.digest ELSE '' END) END AS record
          FROM main.workflow_display_headers h LEFT JOIN owner_current d ON d.instance=h.instance_id;
        RELEASE install_reader;").map_err(storage)?;
    Ok(Overlay::Joined)
}
