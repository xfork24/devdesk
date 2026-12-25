use super::*;

fn discussion_permission() -> Error {
    err("permission_denied", "此讨论不属于领域页面的授权范围")
}

fn owned_discussion_role(
    catalog: &ConfigurationCatalogSnapshot,
    agent: &str,
    roles: &std::collections::BTreeSet<&str>,
) -> Result<()> {
    let role = catalog
        .record(agent)
        .filter(|record| record.r#type == "agent" && record.scope.is_global())
        .and_then(|record| devdesk_domain::reference_value(&record.refs, "role_ref").as_str())
        .and_then(|role_ref| catalog.record(role_ref))
        .and_then(devdesk_core::package_role_identity);
    if role.is_some_and(|role| roles.contains(role)) {
        Ok(())
    } else {
        Err(discussion_permission())
    }
}

fn discussion_resource(engine: &Engine, kind: &str, id: &Value) -> Result<Value> {
    let key = concurrency::ResourceKey::new(kind, id.as_str().ok_or_else(discussion_permission)?);
    engine
        .store
        .read_resources(&[key])?
        .into_iter()
        .next()
        .and_then(|row| row.value)
        .ok_or_else(discussion_permission)
}

impl Workspace {
    /// Bind detached discussion operations to a Role shipped by the active package.
    /// The detached discussion database is shared with the native workbench.
    pub(crate) fn authorize_domain_discussion(
        &self,
        domain: &str,
        epoch: u64,
        method: &str,
        params: &mut Value,
    ) -> Result<()> {
        let sources = self
            .domain_packages()?
            .domain_sources_at(Some(domain), epoch)?;
        let roles = sources
            .iter()
            .filter(|source| source.r#type == "role")
            .map(|source| source.definition_id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let payload = &params["payload"];
        if matches!(method, "query.role_experience" | "experience.delete") {
            let selection = if method == "experience.delete" {
                payload
            } else {
                params
            };
            return if selection["role_id"]
                .as_str()
                .is_some_and(|role| roles.contains(role))
            {
                Ok(())
            } else {
                Err(discussion_permission())
            };
        }

        let select_agent = |agent: &Value| {
            let (catalog, _, _) = self.configuration_bundle(Some(epoch))?;
            owned_discussion_role(
                &catalog,
                agent.as_str().ok_or_else(discussion_permission)?,
                &roles,
            )
        };
        let engine = self
            .opened
            .lock()
            .unwrap()
            .get(GLOBAL_DISCUSSION_NAMESPACE)
            .cloned();
        let owned_session = |id: &Value| -> Result<Value> {
            let engine = engine.as_deref().ok_or_else(discussion_permission)?;
            let session = discussion_resource(engine, "session", id)?;
            if session["scope"] != "global" || session["owner_id"] != "global" {
                return Err(discussion_permission());
            }
            let catalog = engine.store.configuration_snapshot()?;
            owned_discussion_role(
                &catalog,
                session["agent"]
                    .as_str()
                    .ok_or_else(discussion_permission)?,
                &roles,
            )?;
            Ok(session)
        };

        match method {
            "query.sessions" => {
                let anchor = &params["workflow_session_id"];
                let agent = if anchor.is_null() {
                    select_agent(&params["agent"])?;
                    params["agent"].clone()
                } else {
                    owned_session(anchor)?["agent"].clone()
                };
                // Do not combine this detached list with a caller-supplied
                // workflow/step or an unbounded Agent selection.
                *params = json!({
                    "scope":"global", "owner_id":"global", "agent":agent,
                    "workflow_session_id":anchor, "offset":params["offset"], "limit":params["limit"]
                });
            }
            "query.session" => {
                owned_session(&params["id"])?;
            }
            "session.open" => {
                if params["target"] != "global"
                    || payload["snapshot_id"].is_string()
                    || payload["predecessor"].is_string()
                    || payload["configured_execution_id"].is_string()
                    || payload["controller_id"].is_string()
                {
                    return Err(discussion_permission());
                }
                if let Some(source) = payload.get("continue_from") {
                    let session = owned_session(&source["session_id"])?;
                    if payload["agent_instance_id"].is_null()
                        || payload["agent_instance_id"]
                            != session["runtime_binding"]["agent_configuration"]["agent_instance_id"]
                    {
                        return Err(discussion_permission());
                    }
                } else {
                    if !payload["agent_instance_id"].is_null() {
                        return Err(discussion_permission());
                    }
                    select_agent(&payload["agent"])?;
                }
            }
            "conversation.cancel" => {
                let engine = engine.as_deref().ok_or_else(discussion_permission)?;
                let turn = discussion_resource(engine, "turn", &params["target"])?;
                owned_session(&turn["session_id"])?;
            }
            "interaction.answer" => {
                let engine = engine.as_deref().ok_or_else(discussion_permission)?;
                let interaction = discussion_resource(engine, "interaction", &params["target"])?;
                owned_session(&interaction["session_id"])?;
            }
            "conversation.send" | "conversation.delete_turn" | "session.delete" => {
                owned_session(&params["target"])?;
            }
            _ => return Err(discussion_permission()),
        }
        Ok(())
    }

    pub(super) fn open_conversation(
        &self,
        e: &Engine,
        command: Command,
        origin: RequestOrigin<'_>,
    ) -> Result<Value> {
        e.open_prepared_session_in_context(
            &self.session_resources(),
            command,
            &origin.context(e.store.project_id())?,
        )
    }
    #[cfg(all(test, feature = "builtin-engineering"))]
    pub(crate) fn performance_discussion_fixture(&self) -> Result<Arc<Engine>> {
        self.initialize_global_discussion()
    }
    pub(crate) fn initialize_global_discussion(&self) -> Result<Arc<Engine>> {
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
        origin: RequestOrigin<'_>,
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
            return self.restore_experience(&params, &e, domain_epoch, origin);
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
                origin,
            );
        }
        if method == "conversation.send" {
            let c = serde_json::from_value(params.clone())
                .map_err(|e| err("invalid_params", e.to_string()))?;
            if let Some(result) = self.send_permission_conversation(&e, c, origin)? {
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
                if let RequestOrigin::Operator(operator) = origin
                    && operator.operator
                    && operator.grant.is_none()
                    && result["active_turn"].is_null()
                {
                    let reviews =
                        crate::assistant::review_cards(&e, &operator.subject, id, &result)?;
                    if !reviews.is_empty() {
                        result["assistant_reviews"] = json!(reviews);
                    }
                }
            }
            return Ok(result);
        }
        e.execute_in_context(
            method,
            serde_json::from_value(params).map_err(|e| err("invalid_params", e.to_string()))?,
            &origin.context(e.store.project_id())?,
        )
    }
}
