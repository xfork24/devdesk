use super::*;

pub struct SqliteStore {
    pub(super) connection: connection_pool::ConnectionPool,
    pub(super) source_views: Mutex<std::collections::BTreeMap<String, Value>>,
    pub(super) catalog_cache: configuration_cache::CatalogCache,
    pub(super) changes: store_changes::StoreChanges,
    pub(super) root: PathBuf,
    pub(super) _lock: File,
    pub(super) project_id: Option<String>,
    pub(super) work_purge_cleanup: Mutex<()>,
    pub(super) history_cursor: Mutex<HistoryCursor>,
}

#[derive(Default)]
pub(super) struct HistoryCursor {
    pub(super) completed: Option<u64>,
    pub(super) retry: Option<(u64, std::time::Instant)>,
}

impl HistoryCursor {
    pub(super) fn due(&self, cursor: u64, now: std::time::Instant) -> bool {
        self.completed != Some(cursor)
            && !self
                .retry
                .is_some_and(|(at, until)| at == cursor && now < until)
    }
}

#[cfg(test)]
#[test]
fn deferred_removal_is_not_completed_history() {
    let now = std::time::Instant::now();
    let until = now + std::time::Duration::from_secs(300);
    let mut progress = HistoryCursor::default();
    assert!(progress.due(9, now));
    progress.retry = Some((9, until));
    assert!(!progress.due(9, now));
    assert!(progress.due(9, until));
    assert!(progress.due(10, now));
    assert!(HistoryCursor::default().due(9, now));
    progress.completed = Some(9);
    assert!(!progress.due(9, until));
    assert!(progress.due(10, until));
}
impl Drop for SqliteStore {
    fn drop(&mut self) {
        if let Some(o) = self.connection.owners() {
            o.stop()
        }
        if let Err(error) = self.connection.checkpoint() {
            eprintln!("DevDesk pending owner checkpoint: {}", error.code);
        }
        // Explicit release also fences transient descriptors inherited by a concurrently
        // spawned child before exec closes them; reopening must not wait on that child.
        let _ = fs2::FileExt::unlock(&self._lock);
    }
}
impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self> {
        factory_bundle::initialize()?;
        let (root, lock) = lock_dataset(path)?;
        schema_migration::require_no_pending(&root)?;
        schema_migration::check_old_filename(&root)?;
        require(
            !root.join("global.sqlite3").exists(),
            "此目录是全局配置库；请打开其项目数据库",
        )?;
        let mut connection = open_engineering_connection(&root.join("project.sqlite3"))?;
        feature_pack::migrate_directory(&root)?;
        feature_pack::recover_replacements(&connection, &root)?;
        if !connection
            .query_row("SELECT contract FROM dataset_layout WHERE id=1", [], |r| {
                r.get::<_, String>(0)
            })
            .is_ok_and(|layout| {
                matches!(
                    layout.as_str(),
                    feature_pack::LAYOUT | feature_projection::LAYOUT
                )
            })
        {
            fs::create_dir_all(root.join("artifacts")).map_err(storage)?;
        }
        if !payload_store::enabled(&connection)? {
            project_storage::maintain(&mut connection, &root)?;
        }
        source_store::update_builtin_codex_name(&connection)?;
        Ok(Self {
            connection: connection_pool::ConnectionPool::new_engineering(
                &root.join("project.sqlite3"),
                connection,
            )?,
            source_views: Mutex::new(Default::default()),
            catalog_cache: Default::default(),
            changes: Default::default(),
            root,
            _lock: lock,
            project_id: None,
            work_purge_cleanup: Mutex::new(()),
            history_cursor: Mutex::default(),
        })
    }
    /// Flat, isolated project root for offline legacy fixtures. Production must
    /// use the explicit per-project path and reserved project identity.
    #[cfg(feature = "test-fixtures")]
    pub fn open_fixture(path: &Path) -> Result<Self> {
        let mut store = Self::open(path)?;
        let projects = load_table::<Project>(&*store.connection.read()?, "projects")?;
        require(projects.len() <= 1, "离线测试根只能包含一个项目")?;
        store.project_id = Some(
            projects
                .first()
                .map(|p| p.id.clone())
                .unwrap_or_else(devdesk_core::id),
        );
        Ok(store)
    }
    pub fn maintain_runtime_storage(&self, data_root: &Path) {
        let result = self
            .connection
            .read()
            .and_then(|conn| storage_maintenance::maintain(data_root, &self.root, &conn));
        if let Err(error) = result {
            eprintln!("DevDesk runtime storage maintenance: {}", error.message);
        }
    }
    pub fn open_project(data_root: &Path, project_id: &str) -> Result<Self> {
        let root = Self::project_path(data_root, project_id)?;
        let mut store = Self::open(&root)?;
        store.project_id = Some(project_id.into());
        let projects = load_table::<Project>(&*store.connection.read()?, "projects")?;
        require(
            projects.len() <= 1 && projects.iter().all(|p| p.id == project_id),
            "项目数据库身份不匹配",
        )?;
        if !projects.is_empty() {
            store.connection.project_fact(project_id)?;
            store.connection.clock_fact()?;
            store.connection.writer_fact()?;
        }
        Ok(store)
    }
    pub fn read_project_snapshot(data_root: &Path, project_id: &str) -> Result<ProjectState> {
        let root = Self::project_path(data_root, project_id)?;
        let conn = connection_pool::ManagedConnection::read_only(&root.join("project.sqlite3"))?;
        feature_projection::mount(&conn)?;
        conn.execute_batch("SAVEPOINT read_snapshot;")
            .map_err(storage)?;
        let state = Self::load(&conn)?;
        require(
            state.projects.iter().all(|p| p.id == project_id),
            "历史项目身份不符",
        )?;
        Ok(state)
    }
    pub fn read_project_catalog(
        data_root: &Path,
        project_id: &str,
    ) -> Result<std::sync::Arc<ConfigurationCatalogSnapshot>> {
        let root = Self::project_path(data_root, project_id)?;
        let catalog = configuration_cache::read_only(&root.join("project.sqlite3"), true)?;
        require(
            catalog.state.projects.iter().all(|p| p.id == project_id),
            "历史项目身份不符",
        )?;
        Ok(catalog)
    }
    pub fn read_global_discussion_catalog(
        data_root: &Path,
    ) -> Result<std::sync::Arc<ConfigurationCatalogSnapshot>> {
        configuration_cache::read_only(
            &Self::global_discussion_path(data_root)?.join("project.sqlite3"),
            true,
        )
    }
    pub fn global_discussion_path(data_root: &Path) -> Result<PathBuf> {
        let parent = data_root.join("conversations");
        let root = parent.join("global");
        reject_symlink(&parent)?;
        reject_symlink(&root)?;
        Ok(root)
    }
    pub fn read_global_discussion_snapshot(data_root: &Path) -> Result<ProjectState> {
        let path = Self::global_discussion_path(data_root)?.join("project.sqlite3");
        if !path.is_file() {
            return Ok(ProjectState::default());
        }
        let conn = connection_pool::ManagedConnection::read_only(&path)?;
        conn.execute_batch("SAVEPOINT read_snapshot;")
            .map_err(storage)?;
        Self::load(&conn)
    }
    pub fn project_path(data_root: &Path, project_id: &str) -> Result<PathBuf> {
        require(uuid::Uuid::parse_str(project_id).is_ok(), "无效项目 ID")?;
        let external = domain_packages::project_storage_root(data_root, project_id)?;
        Self::project_path_in(external.as_deref().unwrap_or(data_root), project_id)
    }
    pub(super) fn project_path_in(data_root: &Path, project_id: &str) -> Result<PathBuf> {
        let parent = data_root.join("projects");
        let root = parent.join(project_id);
        reject_symlink(&parent)?;
        reject_symlink(&root)?;
        for name in [
            "project.sqlite3",
            "project.sqlite3-wal",
            "project.sqlite3-shm",
            ".devdesk-dataset",
            ".devdesk.lock",
            "artifacts",
        ] {
            reject_symlink(&root.join(name))?;
        }
        Ok(root)
    }
    pub(super) fn load(conn: &Connection) -> Result<ProjectState> {
        Self::load_with(conn, &mut Default::default())
    }
    pub(super) fn load_cached(&self, conn: &Connection) -> Result<ProjectState> {
        let mut memo = self.source_views.lock().map_err(storage)?.clone();
        // A plan descriptor contains only immutable source revisions and fixed choices.
        // Keep a bounded request-independent memory cache; it never crosses the storage boundary.
        if memo.len() >= 128 {
            memo.clear();
        }
        let state = Self::load_with(conn, &mut memo)?;
        if memo.len() <= 128 {
            *self.source_views.lock().map_err(storage)? = memo;
        }
        Ok(state)
    }
    // Table loads interleave with view refreshes: later tables restore against
    // views rebuilt from earlier fields, so a struct literal is not equivalent.
    #[allow(clippy::field_reassign_with_default)]
    pub(super) fn load_with(
        conn: &Connection,
        memo: &mut std::collections::BTreeMap<String, Value>,
    ) -> Result<ProjectState> {
        let _span = performance::Span::new("project.full_snapshot");
        source_views::begin_snapshot(memo);
        let mut s = ProjectState::default();
        s.governance = source_store::load_records(conn)?;
        s.orchestration_wakeups = load_table(conn, "orchestration_wakeups")?;
        s.orchestration_leases = load_table(conn, "orchestration_leases")?;
        let turns: Vec<Value> = load_table(conn, "turns")?;
        s.conversation_events = load_table(conn, "conversation_events")?;
        s.interactions = load_table(conn, "interactions")?;
        s.proposals = load_table(conn, "proposals")?;
        let executions: Vec<Value> = load_table(conn, "executions")?;
        for table in ["extension_operations", "extension_resources"] {
            let rows: Vec<Value> = load_table(conn, table)?;
            if !rows.is_empty() {
                s.extension_tables.insert(table.into(), rows);
            }
        }
        s.projects = load_table::<Project>(conn, "projects")?;
        s.documents = load_table::<Document>(conn, "documents")?;
        s.refresh_configuration_views()?;
        s.turns = turns
            .into_iter()
            .map(|v| {
                source_views::restore_with(&s, &v, memo)
                    .and_then(|v| serde_json::from_value(v).map_err(storage))
            })
            .collect::<Result<_>>()?;
        s.executions = executions
            .into_iter()
            .map(|v| {
                source_views::restore_with(&s, &v, memo)
                    .and_then(|v| serde_json::from_value(v).map_err(storage))
            })
            .collect::<Result<_>>()?;
        let sessions: Vec<Value> = load_table(conn, "sessions")?;
        s.sessions = sessions
            .into_iter()
            .map(|v| {
                source_views::restore_with(&s, &v, memo)
                    .and_then(|v| serde_json::from_value(v).map_err(storage))
            })
            .collect::<Result<_>>()?;
        s.contexts = load_table::<Context>(conn, "contexts")?;
        let snapshots: Vec<Value> = load_table(conn, "snapshots")?;
        s.snapshots = snapshots
            .into_iter()
            .map(|v| {
                source_views::restore_with(&s, &v, memo)
                    .and_then(|v| serde_json::from_value(v).map_err(storage))
            })
            .collect::<Result<_>>()?;
        s.artifacts = load_table::<Artifact>(conn, "artifacts")?;
        s.events = load_table::<Event>(conn, "events")?;
        s.refresh_configuration_views()?;
        source_store::restore_records(&mut s, memo)?;
        Ok(s)
    }
    #[cfg(any(test, feature = "test-fixtures"))]
    pub(super) fn save(conn: &Connection, s: &ProjectState, before: &ProjectState) -> Result<()> {
        // Even offline fixture seeding must not overwrite a concurrent native
        // resource commit made after its original snapshot.
        guard_fixture_revisions(conn, "turn", &s.turns, &before.turns)?;
        guard_fixture_revisions(conn, "session", &s.sessions, &before.sessions)?;
        guard_fixture_revisions(conn, "interaction", &s.interactions, &before.interactions)?;
        guard_fixture_revisions(conn, "project", &s.projects, &before.projects)?;
        guard_fixture_revisions(conn, "context", &s.contexts, &before.contexts)?;
        guard_fixture_revisions(conn, "proposal", &s.proposals, &before.proposals)?;
        for (kind, table) in [
            ("extension_operation", "extension_operations"),
            ("extension_resource", "extension_resources"),
        ] {
            guard_fixture_revisions(
                conn,
                kind,
                s.extension_table(table),
                before.extension_table(table),
            )?;
        }
        save_table(
            conn,
            "orchestration_wakeups",
            &s.orchestration_wakeups,
            &before.orchestration_wakeups,
        )?;
        save_table(
            conn,
            "orchestration_leases",
            &s.orchestration_leases,
            &before.orchestration_leases,
        )?;
        source_store::save_records(conn, s, before)?;
        let turns = s
            .turns
            .iter()
            .filter(|v| {
                before
                    .turns
                    .iter()
                    .find(|old| old.id == v.id)
                    .is_none_or(|old| json!(old) != json!(v))
            })
            .map(|v| source_views::pack(s, &json!(v)))
            .collect::<Result<Vec<_>>>()?;
        let old = Vec::<Value>::new();
        save_table(conn, "turns", &turns, &old)?;
        save_table(
            conn,
            "conversation_events",
            &s.conversation_events,
            &before.conversation_events,
        )?;
        save_table(conn, "interactions", &s.interactions, &before.interactions)?;
        save_table(conn, "proposals", &s.proposals, &before.proposals)?;
        let executions = s
            .executions
            .iter()
            .filter(|v| {
                before
                    .executions
                    .iter()
                    .find(|old| old.id == v.id)
                    .is_none_or(|old| json!(old) != json!(v))
            })
            .map(|v| source_views::pack(s, &json!(v)))
            .collect::<Result<Vec<_>>>()?;
        save_table(conn, "executions", &executions, &[])?;
        for table in ["extension_operations", "extension_resources"] {
            save_table(
                conn,
                table,
                s.extension_table(table),
                before.extension_table(table),
            )?;
        }
        save_table(conn, "projects", &s.projects, &before.projects)?;
        save_table(conn, "documents", &s.documents, &before.documents)?;
        let sessions = s
            .sessions
            .iter()
            .filter(|v| {
                before
                    .sessions
                    .iter()
                    .find(|old| old.id == v.id)
                    .is_none_or(|old| json!(old) != json!(v))
            })
            .map(|v| source_views::pack(s, &json!(v)))
            .collect::<Result<Vec<_>>>()?;
        let old = Vec::<Value>::new();
        save_table(conn, "sessions", &sessions, &old)?;
        save_table(conn, "contexts", &s.contexts, &before.contexts)?;
        let snapshots = s
            .snapshots
            .iter()
            .filter(|v| before.snapshots.iter().all(|old| old.id != v.id))
            .map(|v| source_views::pack(s, &json!(v)))
            .collect::<Result<Vec<_>>>()?;
        save_table(conn, "snapshots", &snapshots, &[])?;
        save_table(conn, "artifacts", &s.artifacts, &before.artifacts)?;
        append_events(conn, &s.events, &before.events)?;
        for row in s
            .governance
            .iter()
            .filter(|r| r.r#type == "workflow_instance")
        {
            workflow_projection::refresh_root(conn, &row.id)?;
        }
        Ok(())
    }
}
impl SqliteStore {
    // Offline fixture setup is feature gated and never called by Host commands.
    #[cfg(feature = "test-fixtures")]
    pub(super) fn fixture_transaction(
        &self,
        key: Option<(&str, &str)>,
        guards: Option<&concurrency::ReadSet>,
        action: &mut dyn FnMut(&mut ProjectState) -> Result<Value>,
    ) -> Result<Value> {
        if let Some(guards) = guards {
            guards.validate()?;
        }
        let _span = performance::Span::new("project.transaction");
        let conn = self.connection.lock().map_err(storage)?;
        if let Some((id, fp)) = key {
            let mut q = conn
                .prepare("SELECT fingerprint,CAST(result AS TEXT) FROM operations WHERE id=?1")
                .map_err(storage)?;
            let mut rows = q.query([id]).map_err(storage)?;
            if let Some(row) = rows.next().map_err(storage)? {
                let saved: String = row.get(0).map_err(storage)?;
                require(
                    project_storage::fingerprint_matches(&saved, fp),
                    "command_id 被不同参数复用",
                )?;
                let result: String = row.get(1).map_err(storage)?;
                return source_views::restore(
                    &self.load_cached(&conn)?,
                    &payload_store::decode_result(&conn, &result)?,
                );
            }
        }
        conn.execute_batch("SAVEPOINT read_snapshot;")
            .map_err(storage)?;
        let mut state = self.load_cached(&conn)?;
        let execution_versions = {
            let mut query = conn
                .prepare_cached(
                    "SELECT resource_id,revision FROM resource_versions WHERE kind='execution'",
                )
                .map_err(storage)?;
            query
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?)))
                .map_err(storage)?
                .collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()
                .map_err(storage)?
        };
        conn.execute_batch("RELEASE read_snapshot;")
            .map_err(storage)?;
        let before = state.clone();
        drop(conn);
        let result = action(&mut state)?;
        normalize_fixture_revisions(&mut state.projects, &before.projects)?;
        normalize_fixture_revisions(&mut state.contexts, &before.contexts)?;
        normalize_fixture_revisions(&mut state.sessions, &before.sessions)?;
        normalize_fixture_revisions(&mut state.turns, &before.turns)?;
        normalize_fixture_revisions(&mut state.interactions, &before.interactions)?;
        normalize_fixture_revisions(&mut state.proposals, &before.proposals)?;
        for table in ["extension_operations", "extension_resources"] {
            normalize_fixture_revisions(
                state.extension_table_mut(table),
                before.extension_table(table),
            )?;
        }

        let changed = serde_json::to_vec(&before).map_err(storage)?
            != serde_json::to_vec(&state).map_err(storage)?;
        // Idle observations cannot introduce a new invalid state. Avoid parsing
        // and hashing every historical task/plan again on each empty poll.
        if changed {
            state.validate_governance(&before)?;
            state.validate_conversations(&before)?;
            devdesk_core::validate_extension_project_state(&before, &state)?;
        }
        if let Some(id) = &self.project_id {
            require(
                state.projects.len() <= 1 && state.projects.iter().all(|p| &p.id == id),
                "项目数据库不能写入其他项目",
            )?;
        }
        let mut conn = self.connection.lock().map_err(storage)?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage)?;
        if let Some(guards) = guards {
            resource_commits::verify_read_set(&tx, guards)?;
        }
        if changed {
            let old = before
                .executions
                .iter()
                .map(|e| (&e.id, e))
                .collect::<std::collections::HashMap<_, _>>();
            let mut versions = Vec::new();
            for next in &state.executions {
                if old.get(&next.id).is_some_and(|prior| *prior == next) {
                    continue;
                }
                let revision = if old.contains_key(&next.id) {
                    *execution_versions
                        .get(&next.id)
                        .ok_or_else(|| err("storage", "原 worker 缺少技术版本"))?
                } else {
                    0
                };
                versions.push(concurrency::ResourceVersion {
                    resource: concurrency::ResourceKey::new("execution", &next.id),
                    revision,
                });
            }
            resource_commits::verify_read_set(&tx, &concurrency::ReadSet::new(versions)?)?;
            Self::save(&tx, &state, &before)?;
        }
        if let Some((id, fp)) = key {
            tx.execute(
                "INSERT INTO operations(id,fingerprint,result) VALUES(?1,?2,?3)",
                rusqlite::params![id, fp, source_views::pack(&state, &result)?.to_string()],
            )
            .map_err(storage)?;
        }
        tx.commit().map_err(storage)?;
        if catalog_changed(&before, &state) {
            self.catalog_cache.invalidate()?;
        }
        drop(conn);
        if changed {
            self.changes.notify();
        }
        Ok(result)
    }
}

#[cfg(feature = "test-fixtures")]
impl SqliteStore {
    /// Measure consumer catch-up separately from the public cursor read.
    pub fn publish_fixture_index(&self) -> Result<()> {
        if let Some(owners) = self.connection.owners() {
            owners.flush(&self.connection)?;
        }
        Ok(())
    }
}
