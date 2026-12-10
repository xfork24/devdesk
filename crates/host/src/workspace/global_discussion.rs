use super::*;

impl Workspace {
    pub(super) fn open_conversation(&self, e: &Engine, command: Command) -> Result<Value> {
        e.open_prepared_session(&self.session_resources(), command)
    }
    #[cfg(all(test, feature = "builtin-engineering"))]
    pub(crate) fn performance_discussion_fixture(&self) -> Result<Arc<Engine>> {
        self.initialize_global_discussion()
    }
    pub(super) fn initialize_global_discussion(&self) -> Result<Arc<Engine>> {
        let cell = self
            .loading
            .lock()
            .map_err(|e| err("storage", e.to_string()))?
            .entry(GLOBAL_DISCUSSION_NAMESPACE.into())
            .or_default()
            .clone();
        let result = cell
            .get_or_init(|| {
                let _publication = self
                    .reset_publication
                    .lock()
                    .map_err(|e| err("storage", e.to_string()))?;
                let data = PathBuf::from(self.global.root());
                let root = SqliteStore::global_discussion_path(&data)?;
                let store = SqliteStore::open(&root)?;
                store.maintain_runtime_storage(&data);
                let e = engine(Arc::new(store), &self.adapters, &data);
                e.store.subscribe_changes(self.background.wake.listener());
                self.sync_configuration(&e)?;
                e.bootstrap()?;
                self.opened
                    .lock()
                    .map_err(|e| err("storage", e.to_string()))?
                    .insert(GLOBAL_DISCUSSION_NAMESPACE.into(), e.clone());
                Ok(e)
            })
            .clone();
        if result.is_err() {
            let mut loading = self
                .loading
                .lock()
                .map_err(|e| err("storage", e.to_string()))?;
            if loading
                .get(GLOBAL_DISCUSSION_NAMESPACE)
                .is_some_and(|current| Arc::ptr_eq(current, &cell))
            {
                loading.remove(GLOBAL_DISCUSSION_NAMESPACE);
            }
        }
        result
    }
    pub(super) fn global_conversation_dispatch(
        &self,
        method: &str,
        params: Value,
        domain_epoch: Option<u64>,
    ) -> Result<Value> {
        require(params["project_id"].is_null(), "全局讨论不能同时指定项目")?;
        let existing = {
            self.opened
                .lock()
                .unwrap()
                .get(GLOBAL_DISCUSSION_NAMESPACE)
                .cloned()
        };
        let read =
            method.starts_with("query.") || matches!(method, "session.list" | "session.read");
        if read && existing.is_none() {
            return if matches!(method, "query.sessions" | "session.list") {
                Ok(json!({"sessions":[],"total":0}))
            } else {
                Err(err("not_found", "全局讨论尚未建立"))
            };
        }
        let e = if let Some(e) = existing {
            e
        } else {
            self.initialize_global_discussion()?
        };
        if !read {
            self.sync_configuration(&e)?;
        }
        if (method == "session.open" || method == "experience.restore")
            && let Some(instance) = params["payload"]["agent_instance_id"].as_str()
        {
            let sources = experience::discussion_catalog(
                Path::new(&self.global.root()),
                self.project_visibility(domain_epoch)?.as_ref(),
            )?;
            e.import_discussion_agent(&sources, instance)?;
        }
        if method == "experience.restore" {
            return self.restore_experience(&params, &e, domain_epoch);
        }
        if method == "session.open" {
            require(params["target"] == "global", "全局讨论必须以 global 为目标")?;
            if params["payload"]["agent_instance_id"].is_null()
                && let Some(agent) = params["payload"]["agent"].as_str()
            {
                let (catalog, _, _) = self.configuration_bundle(domain_epoch)?;
                e.import_discussion_agent_revision(&catalog, agent)?;
            }
            return self.open_conversation(
                &e,
                serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?,
            );
        }
        if method == "conversation.send" {
            let c = serde_json::from_value(params.clone())
                .map_err(|e| err("invalid_params", e.to_string()))?;
            if let Some(result) = self.send_permission_conversation(&e, c)? {
                return Ok(result);
            }
        }
        if method.starts_with("query.") || ["session.list", "session.read"].contains(&method) {
            let name = match method {
                "session.list" => "query.sessions",
                "session.read" => "query.session",
                _ => method,
            };
            let _cache = feature_read_scope(Path::new(&e.store.root()), name, &params);
            let mut result = e.query(name, &params, self.global.concurrency()?)?;
            if name == "query.session"
                && let Some(id) = params["id"].as_str()
            {
                result["permission_status"] = self.permission_session_status(&e, id)?;
            }
            return Ok(result);
        }
        e.execute(
            method,
            serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?,
        )
    }
}
