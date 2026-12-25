use super::*;

// A log lookup after a stop uses a persisted Session's project via directory search; no arbitrary path input.
pub(super) struct SessionPath<'a> {
    pub(super) session: &'a str,
}
impl SessionPath<'_> {
    pub(super) fn log(&self, root: &Path, op: &str) -> Result<Option<PathBuf>> {
        require(
            uuid::Uuid::parse_str(self.session).is_ok() && uuid::Uuid::parse_str(op).is_ok(),
            "运行实例 ID 无效",
        )?;
        let detached = SqliteStore::global_discussion_path(root)?
            .join("execution/sessions")
            .join(self.session)
            .join("coordinator")
            .join(format!("{op}.jsonl"));
        if detached.is_file() {
            reject_symlink(&detached)?;
            return Ok(Some(detached));
        }
        let external_log = |project: PathBuf| -> Result<Option<PathBuf>> {
            let path = project
                .join("execution/sessions")
                .join(self.session)
                .join("coordinator")
                .join(format!("{op}.jsonl"));
            if path.is_file() {
                reject_symlink(&path)?;
                Ok(Some(path))
            } else {
                Ok(None)
            }
        };
        for project in crate::domain_packages::externally_stored_projects(root)? {
            let path = match SqliteStore::project_path(root, &project) {
                Ok(path) => path,
                Err(error) if error.code == crate::domain_packages::DOMAIN_STORAGE_UNAVAILABLE => {
                    continue;
                }
                Err(error) => return Err(error),
            };
            if let Some(log) = external_log(path)? {
                return Ok(Some(log));
            }
        }
        let projects = match fs::read_dir(root.join("projects")) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(storage(e)),
        };
        for entry in projects {
            let entry = entry.map_err(storage)?;
            if entry.file_type().map_err(storage)?.is_dir()
                && let Some(log) = external_log(entry.path())?
            {
                return Ok(Some(log));
            }
        }
        Ok(None)
    }
}

pub(super) fn dynamic_tools(binding: &RuntimeBinding) -> Result<Vec<Value>> {
    let mut dynamic = Vec::new();
    if let Some(lock) = binding
        .agent_configuration
        .as_ref()
        .and_then(|a| a.integration_lock.as_ref())
    {
        dynamic.extend(lock.tools.iter().map(|t|json!({"type":"function","name":t.definition.qualified_name,"description":t.definition.description,"inputSchema":t.definition.input_schema})));
        if binding.installation.key.provider != HarnessProvider::Dsh {
            dynamic.extend(lock.unbound_tools.iter().map(|t|json!({"type":"function","name":t.data["qualified_name"],"description":t.name,"inputSchema":t.data["input_schema"]})));
        }
        // Domain tools are the package's own; they reach the provider like kernel tools.
        for tool in lock.platform_tools.iter().chain(&lock.domain_tools) {
            // Capability is the available catalog; the frozen step Profile is
            // the actual scope. Do not advertise tools this execution cannot use.
            if binding
                .permissions
                .as_ref()
                .and_then(|p| p.binding_lock.as_ref())
                .is_some_and(|permissions| {
                    permissions
                        .harness
                        .profile
                        .policy
                        .tool_refs
                        .as_ref()
                        .is_some_and(|refs| !refs.contains(&tool.id))
                })
            {
                continue;
            }
            let definition: ToolDefinition = tool.decode()?;
            let scoped = devdesk_core::workflow_lint_schema(&definition, binding.work_type)?;
            let schema = scoped.as_ref().unwrap_or(&definition.input_schema);
            let description = scoped
                .as_ref()
                .and_then(|s| s["description"].as_str())
                .or(definition.description.as_deref())
                .unwrap_or(&tool.name);
            dynamic.push(json!({"type":"function","name":definition.call_name(),"description":description,"inputSchema":schema}));
        }
    }
    if binding
        .agent_configuration
        .as_ref()
        .is_some_and(|a| a.context_protocol.as_deref() == Some(AGENT_CONTEXT_PROTOCOL))
    {
        dynamic.extend(devdesk_core::agent_context_tools()?.into_iter().map(|t|json!({"type":"function","name":t.call_name(),"description":t.description.as_deref().unwrap_or(&t.qualified_name),"inputSchema":t.input_schema})));
    }
    Ok(dynamic)
}
