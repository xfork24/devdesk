//! Project-bound manager tools. No tool accepts an arbitrary RPC method or database path.
use crate::*;
use std::sync::Arc;
/// Reads that change nothing, though old revisions never advertised them as read-only calls.
const READS: HandlerContract =
    HandlerContract::pure(&[ToolCategory::Manager, ToolCategory::DataPlane])
        .with(ToolSemantics::standard());
const CONFIGURATION_READS: HandlerContract =
    HandlerContract::pure(&[ToolCategory::Manager]).with(ToolSemantics::standard());
const CONFIGURATION_WRITES: HandlerContract =
    HandlerContract::project_write(&[ToolCategory::Manager]);

crate::handler_registrations! {
    /// Manager tools served by [`read_project_knowledge`] and the configuration commands.
    pub(crate) const HANDLERS = [
        "project.overview" => READS,
        "project.records.list" => READS,
        "project.record.read" => READS,
        "project.artifact.read" => READS,
        "project.resources" => READS,
        "configuration.catalog" => HandlerContract::pure(&[ToolCategory::Manager]),
        "configuration.read" => HandlerContract::pure(&[ToolCategory::Manager]),
        "configuration.usage" => CONFIGURATION_READS,
        "configuration.change.preview" => CONFIGURATION_WRITES,
        "configuration.change.apply" => CONFIGURATION_WRITES,
        "configuration.transfer.stage" => CONFIGURATION_WRITES,
        "configuration.transfer.apply" => CONFIGURATION_WRITES,
        "configuration.transfer.cancel" => CONFIGURATION_WRITES,
        "configuration.transfer.status" => CONFIGURATION_READS,
    ];
}

/// Tools offered to a project manager: the handlers whose category is `manager`, in
/// registration order.
pub fn manager_tools() -> Vec<&'static str> {
    crate::handler_registry::handlers_in_category(ToolCategory::Manager)
}
#[derive(Clone)]
pub struct ManagerServices {
    pub shared: Arc<Engine>,
    pub inventory: Arc<dyn ports::ProjectInventory>,
}
pub(crate) fn manager_operation(method: &str) -> &str {
    match method {
        "spec.lint" | "configuration.change.preview" | "configuration.transfer.stage" => {
            "configuration.preview"
        }
        "configuration.change.apply"
        | "configuration.transfer.apply"
        | "configuration.transfer.cancel" => "configuration.apply",
        m if m.starts_with("configuration.") => "configuration.read",
        _ => "project.read",
    }
}
pub(crate) fn sanitize(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map {
                if [
                    "credential_ref",
                    "credential_reference",
                    "access_token",
                    "refresh_token",
                    "api_key",
                    "password",
                    "authorization",
                    "secret",
                ]
                .contains(&key.to_ascii_lowercase().as_str())
                {
                    *value = json!("[redacted]");
                } else {
                    sanitize(value);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                sanitize(item)
            }
        }
        _ => {}
    }
}
pub(crate) fn chunk(value: &Value, p: &Value) -> Result<Value> {
    let digest = configuration_hash(value);
    require(
        p["value_digest"].as_str().is_none_or(|d| d == digest),
        "读取来源已变化，请从起点重新读取",
    )?;
    let body = value.to_string();
    let offset = p["offset"].as_u64().unwrap_or(0) as usize;
    require(
        offset <= body.len() && body.is_char_boundary(offset),
        "分块游标越界",
    )?;
    let mut end = (offset + p["max_bytes"].as_u64().unwrap_or(16384).clamp(1024, 65536) as usize)
        .min(body.len());
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    Ok(
        json!({"redaction":"known_credential_fields","value_digest":digest,"offset":offset,"value_chunk":&body[offset..end],"total_bytes":body.len(),"next_offset":if end<body.len(){Some(end)}else{None},"complete":end==body.len()}),
    )
}
fn record_kinds() -> &'static [&'static str] {
    &[
        "projects",
        "documents",
        "sessions",
        "contexts",
        "snapshots",
        "artifacts",
        "events",
        "turns",
        "conversation_events",
        "interactions",
        "proposals",
        "executions",
        "extension_operations",
        "extension_resources",
        "governance",
        "orchestration_leases",
        "orchestration_wakeups",
    ]
}
// Select the requested family before encoding any data. In particular, an exact
// configuration read must never serialize conversation history or frozen plans.
macro_rules! with_rows {
    ($s:expr, $kind:expr, $rows:ident => $body:expr) => {
        match $kind {
            "projects" => {
                let $rows = &$s.projects;
                $body
            }
            "documents" => {
                let $rows = &$s.documents;
                $body
            }
            "sessions" => {
                let $rows = &$s.sessions;
                $body
            }
            "contexts" => {
                let $rows = &$s.contexts;
                $body
            }
            "snapshots" => {
                let $rows = &$s.snapshots;
                $body
            }
            "artifacts" => {
                let $rows = &$s.artifacts;
                $body
            }
            "events" => {
                let $rows = &$s.events;
                $body
            }
            "turns" => {
                let $rows = &$s.turns;
                $body
            }
            "conversation_events" => {
                let $rows = &$s.conversation_events;
                $body
            }
            "interactions" => {
                let $rows = &$s.interactions;
                $body
            }
            "proposals" => {
                let $rows = &$s.proposals;
                $body
            }
            "executions" => {
                let $rows = &$s.executions;
                $body
            }
            "governance" => {
                let $rows = &$s.governance;
                $body
            }
            "orchestration_leases" => {
                let $rows = &$s.orchestration_leases;
                $body
            }
            "orchestration_wakeups" => {
                let $rows = &$s.orchestration_wakeups;
                $body
            }
            _ => Err(err("invalid_params", "未知项目资料类型")),
        }
    };
}
fn visible(s: &ProjectState, r: &ConfigurationRecord, project: &str) -> bool {
    if r.is_definition() {
        configuration_visible(s, r, Some(project))
    } else {
        r.scope.visible_from(&Scope::project(project))
    }
}
fn rows(s: &ProjectState, kind: &str, project: &str) -> Result<Vec<Value>> {
    let encode = |r| serde_json::to_value(r).map_err(|e| err("serialization", e.to_string()));
    let mut rows = if kind == "governance" {
        s.governance
            .iter()
            .filter(|r| visible(s, r, project))
            .map(encode)
            .collect::<Result<Vec<_>>>()?
    } else if matches!(kind, "extension_operations" | "extension_resources") {
        s.extension_table(kind).to_vec()
    } else {
        with_rows!(s,kind,items => items.iter().map(|r|serde_json::to_value(r).map_err(|e|err("serialization",e.to_string()))).collect::<Result<Vec<_>>>())?
    };
    for row in &mut rows {
        sanitize(row);
    }
    Ok(rows)
}
fn row_count(s: &ProjectState, kind: &str, project: &str) -> Result<usize> {
    if kind == "governance" {
        Ok(s.governance
            .iter()
            .filter(|r| visible(s, r, project))
            .count())
    } else if matches!(kind, "extension_operations" | "extension_resources") {
        Ok(s.extension_table(kind).len())
    } else {
        with_rows!(s,kind,items => Ok(items.len()))
    }
}
trait RowId {
    fn matches(&self, wanted: &str) -> bool;
}
impl RowId for String {
    fn matches(&self, wanted: &str) -> bool {
        self == wanted
    }
}
impl RowId for u64 {
    fn matches(&self, wanted: &str) -> bool {
        let current = self.to_string();
        current == wanted
    }
}
fn row(s: &ProjectState, kind: &str, project: &str, id: &str) -> Result<Value> {
    let record = if kind == "governance" {
        s.governance
            .iter()
            .find(|r| r.id == id && visible(s, r, project))
            .map(serde_json::to_value)
            .transpose()
            .map_err(|e| err("serialization", e.to_string()))?
    } else if matches!(kind, "extension_operations" | "extension_resources") {
        s.extension_table(kind)
            .iter()
            .find(|r| {
                r["id"].as_str() == Some(id)
                    || r["id"].as_u64().is_some_and(|n| n.to_string() == id)
            })
            .cloned()
    } else {
        with_rows!(s,kind,items => items.iter().find(|r|r.id.matches(id)).map(serde_json::to_value).transpose().map_err(|e|err("serialization",e.to_string())))?
    };
    let mut record = record.ok_or_else(|| err("not_found", "项目记录不存在或不可见"))?;
    sanitize(&mut record);
    Ok(record)
}
fn summary(row: &Value) -> Value {
    json!({"id":row["id"],"type":row["type"],"name":row.get("name").or_else(||row.get("title")),"revision":row.get("revision").or_else(||row.get("version")),"status":row.get("status").or_else(||row["data"].get("status")),"content_hash":row["content_hash"],"value_digest":configuration_hash(row)})
}
pub fn render_project_record(selected: &Value, p: &Value) -> Result<Value> {
    let mut row = selected["record"].clone();
    sanitize(&mut row);
    let pointer = p["pointer"].as_str().unwrap_or("");
    let value = row
        .pointer(pointer)
        .ok_or_else(|| err("not_found", "原记录字段缺失"))?;
    let mut result = chunk(value, p)?;
    result["record_ref"] = json!({"kind":p["kind"],"id":p["id"],"revision":row["revision"],"content_hash":row["content_hash"],"pointer":pointer});
    Ok(result)
}
pub fn render_project_artifact(artifact: &Artifact, bytes: Vec<u8>, p: &Value) -> Result<Value> {
    let body =
        String::from_utf8(bytes).map_err(|_| err("unsupported", "二进制产物需要专用查看器"))?;
    let mut result = chunk(&json!(body), p)?;
    result["artifact_ref"] = json!({"id":artifact.id,"sha256":artifact.sha256});
    Ok(result)
}
impl Engine {
    fn manager_project(&self, s: &ProjectState, project: &str, p: &Value) -> Result<()> {
        require(
            self.store.project_id().as_deref() == Some(project)
                && s.projects.len() == 1
                && s.projects[0].id == project,
            "经理工作台需要绑定的单项目服务",
        )?;
        require(
            p["project_id"].as_str().is_none_or(|id| id == project),
            "工具参数不能改变经理项目范围",
        )
    }
    pub fn manager_knowledge(&self, method: &str, project: &str, p: &Value) -> Result<Value> {
        require(
            self.store.project_id().as_deref() == Some(project)
                && p["project_id"].as_str().is_none_or(|id| id == project),
            "项目资料读取跨作用域",
        )?;
        if method == "project.overview" || method == "project.records.list" {
            return self.store.project_records(method, p);
        }
        if method == "project.record.read" {
            return render_project_record(&self.store.project_records(method, p)?, p);
        }
        if method == "project.artifact.read" {
            let selected = self.store.project_records(
                "project.record.read",
                &json!({"kind":"artifacts","id":text(p,"id")?}),
            )?;
            let artifact: Artifact = serde_json::from_value(selected["record"].clone())
                .map_err(|e| err("storage", e.to_string()))?;
            return render_project_artifact(&artifact, self.artifacts.read(&artifact)?, p);
        }
        let catalog = self.store.configuration_snapshot()?;
        self.manager_project(&catalog.state, project, p)?;
        let actual = if method == "project.resources" {
            self.manager_services
                .as_ref()
                .map(|v| v.inventory.runtime_facts())
                .transpose()?
                .unwrap_or(json!({"available":false}))
        } else {
            json!({"available":false})
        };
        read_project_knowledge(
            &catalog.state,
            self.artifacts.as_ref(),
            actual,
            method,
            project,
            p,
        )
    }

    fn manager_change_scope(
        &self,
        s: &ProjectState,
        controller: &WorkflowController,
        change: &ConfigurationChangeSet,
        global: bool,
    ) -> Result<()> {
        let work = if global {
            std::collections::BTreeMap::new()
        } else {
            self.configuration_work_facts(change)?
        };
        if global {
            controller.policy.permits("configuration.global.write")?;
        }
        for operation in &change.operations {
            match operation {
                ConfigurationOperation::Create { source }
                | ConfigurationOperation::Revise { source, .. } => {
                    require(
                        source.scope
                            == if global {
                                Scope::global()
                            } else {
                                Scope::project(&controller.project_id)
                            },
                        "经理不能写入其他项目或隐式扩大范围",
                    )?;
                    if !global && source.r#type == "role" {
                        let role: RoleDefinition = serde_json::from_value(source.data.clone())
                            .map_err(|e| err("invalid_configuration", e.to_string()))?;
                        if let Some(visibility) = role.visibility {
                            require(
                                matches!(visibility,DefinitionVisibility::Projects{project_ids} if project_ids.iter().all(|id|id==&controller.project_id)),
                                "团队主管不能通过 Role 可见性扩展到其他项目",
                            )?;
                        }
                    }
                }
                ConfigurationOperation::SelectProject { project_id, .. } => require(
                    !global && *project_id == controller.project_id,
                    "经理不能采用其他项目配置",
                )?,
                ConfigurationOperation::SelectWork { owner_id, .. } => {
                    require(!global, "共享目录不能选择项目工作")?;
                    require(
                        work.get(owner_id).is_some_and(|fact| {
                            fact.scope.project_id() == Some(controller.project_id.as_str())
                        }),
                        "工作不属于经理项目",
                    )?;
                }
                ConfigurationOperation::Retire { reference, .. } => require(
                    s.configuration(reference)?.scope
                        == if global {
                            Scope::global()
                        } else {
                            Scope::project(&controller.project_id)
                        },
                    "停用目标不属于授权配置库",
                )?,
                ConfigurationOperation::PermissionBindings { bindings } => {
                    let local = self.store.configuration_snapshot()?;
                    let agent = local.state.resolve_agent_with_runtime(
                        &controller.agent_revision_id,
                        controller.role_runtime_binding.as_ref(),
                    )?;
                    let sandbox = permission_selection(&local.state)?.sandbox_ref;
                    let own_sandbox = Some(sandbox.as_str());
                    require(
                        !bindings.iter().any(|b| {
                            b["target"]["revision_id"] == agent.harness_ref
                                || b["target"]["revision_id"].as_str() == own_sandbox
                        }),
                        "经理不能换绑当前会话的权限目标；由人类执行后建立后继会话",
                    )?;
                }
                _ => {}
            }
        }
        Ok(())
    }
    pub(crate) fn manager_tool(
        &self,
        controller: &WorkflowController,
        call: &ConfigurationRecord,
        method: &str,
        p: &Value,
    ) -> Result<Value> {
        let local_catalog = self.store.configuration_snapshot()?;
        self.manager_project(&local_catalog.state, &controller.project_id, p)?;
        let actor = WorkflowActor::Controller {
            controller_id: call.definition_id.clone(),
            session_id: text(&call.data, "session_id")?,
            turn_id: text(&call.data, "turn_id")?,
            epoch: call.data["epoch"].as_u64().unwrap_or(0),
        };
        let action_id = format!("{}:manager-action", call.id);
        let global = p["scope"] == "global";
        let target = if global {
            self.manager_services
                .as_ref()
                .ok_or_else(|| err("unsupported", "未装配共享配置服务"))?
                .shared
                .as_ref()
        } else {
            self
        };
        let fingerprint = configuration_hash(&(method, p, &actor));
        // An already committed write is reconciled even if the initiating session has since ended.
        if method == "configuration.change.apply"
            && let Some(result) = target.store.replay(&action_id, &fingerprint)?
        {
            return Ok(result);
        }
        let authority = self.manager_call_authority(controller, call, method, p)?;
        controller.policy.permits(manager_operation(method))?;
        require(
            !controller
                .policy
                .human_operations
                .contains(manager_operation(method)),
            "配置策略要求人类执行此操作",
        )?;
        if method == "spec.lint" {
            return self.specification_lint(p);
        }
        if method.starts_with("configuration.transfer.") {
            controller.policy.permits("configuration.global.write")?;
            let shared = &self
                .manager_services
                .as_ref()
                .ok_or_else(|| err("unsupported", "未装配共享配置服务"))?
                .shared;
            if method == "configuration.transfer.stage" {
                let global: ConfigurationChangeSet =
                    serde_json::from_value(p["global_changeset"].clone())
                        .map_err(|e| err("invalid_params", e.to_string()))?;
                let local: ConfigurationChangeSet =
                    serde_json::from_value(p["project_changeset"].clone())
                        .map_err(|e| err("invalid_params", e.to_string()))?;
                self.manager_change_scope(
                    &shared.store.configuration_snapshot()?.state,
                    controller,
                    &global,
                    true,
                )?;
                self.manager_change_scope(&local_catalog.state, controller, &local, false)?;
                return shared.stage_configuration_transfer_as(
                    self,
                    Command {
                        command_id: action_id,
                        target: None,
                        expected_revision: None,
                        payload: p.clone(),
                    },
                    &actor,
                );
            }
            let id = text(p, "id")?;
            let transfer_row = shared
                .store
                .read_resources(&[crate::concurrency::ResourceKey::new("governance", &id)])?
                .into_iter()
                .next()
                .ok_or_else(|| err("storage", "跨库操作读取不完整"))?;
            let transfer = ConfigurationRecord::from_storage(
                shared.store.restore_runtime_record(
                    transfer_row
                        .value
                        .as_ref()
                        .ok_or_else(|| err("not_found", "跨库操作缺失"))?,
                )?,
            )?;
            require(
                transfer.r#type == "configuration_transfer"
                    && transfer.data["project_id"] == controller.project_id,
                "跨库操作不属于经理项目",
            )?;
            let mut owner = transfer.data["actor"].clone();
            let mut principal = json!(actor);
            for value in [&mut owner, &mut principal] {
                if let Some(map) = value.as_object_mut() {
                    map.remove("turn_id");
                }
            }
            require(owner == principal, "经理只能继续本会话发起的跨库操作")?;
            return match method {
                "configuration.transfer.apply" => shared.configuration_transfer_command_as(
                    self,
                    &Command {
                        command_id: action_id.clone(),
                        target: Some(id.clone()),
                        expected_revision: p["expected_revision"].as_u64(),
                        payload: p.clone(),
                    },
                    true,
                    &actor,
                ),
                "configuration.transfer.cancel" => shared.configuration_transfer_command_as(
                    self,
                    &Command {
                        command_id: action_id.clone(),
                        target: Some(id.clone()),
                        expected_revision: p["expected_revision"].as_u64(),
                        payload: p.clone(),
                    },
                    false,
                    &actor,
                ),
                _ => Ok(
                    json!({"id":id,"revision":transfer.revision,"status":transfer.data["status"],"project_id":controller.project_id,"result":transfer.data["result"]}),
                ),
            };
        }
        if !["configuration.change.preview", "configuration.change.apply"].contains(&method) {
            let _span = self
                .store
                .observe_native_call(&call.id, "native.manager.read");
            return self.manager_knowledge(method, &controller.project_id, p);
        }
        let change: ConfigurationChangeSet = serde_json::from_value(p["changeset"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        let selected = target.store.configuration_snapshot()?;
        self.manager_change_scope(&selected.state, controller, &change, global)?;
        if method.ends_with("preview") {
            return target.preview_configuration_change_as(&change, &actor);
        }
        if global {
            for project in self
                .manager_services
                .as_ref()
                .unwrap()
                .inventory
                .configuration_catalogs()?
            {
                check_configuration_retirements(
                    &change,
                    &project
                        .state
                        .projects
                        .first()
                        .map(|p| p.title.clone())
                        .unwrap_or_default(),
                    &project.state,
                )?;
            }
        }
        self.commit_manager_configuration(
            target,
            crate::manager_publication::ManagerPublication {
                call,
                method,
                params: p,
                change: &change,
                actor: &actor,
                action: &action_id,
                fingerprint: &fingerprint,
            },
            &selected,
            authority,
        )
    }
}

/// Common, redacted read-only project context for any authorized Agent caller.
pub fn read_project_knowledge(
    s: &ProjectState,
    artifacts: &dyn ArtifactStore,
    runtime_facts: Value,
    method: &str,
    project: &str,
    p: &Value,
) -> Result<Value> {
    require(
        (s.projects.len() == 1 && s.projects[0].id == project)
            || (project == GLOBAL_DISCUSSION_NAMESPACE
                && s.projects.is_empty()
                && matches!(method, "configuration.catalog" | "configuration.read")),
        "项目资料来源不匹配",
    )?;
    match method {
        "project.overview" => {
            let counts = record_kinds()
                .iter()
                .map(|kind| Ok((kind.to_string(), json!(row_count(s, kind, project)?))))
                .collect::<Result<serde_json::Map<String, Value>>>()?;
            Ok(
                json!({"project":s.projects[0],"counts":counts,"record_kinds":record_kinds(),"overview_only":true,
                    "continuation":{"list":"project.records.list","read":"project.record.read","artifact":"project.artifact.read"},"snapshot_digest":configuration_hash(&counts)}),
            )
        }
        "project.records.list" | "configuration.catalog" => {
            let kind = if method == "configuration.catalog" {
                "governance"
            } else {
                p["kind"].as_str().unwrap_or("")
            };
            let mut records = rows(s, kind, project)?;
            if method == "configuration.catalog" {
                records.retain(|v| {
                    serde_json::from_value::<ConfigurationRecord>(v.clone())
                        .is_ok_and(|r| r.is_definition() || r.r#type == "agent_instance")
                });
            }
            if let Some(family) = p["type"].as_str() {
                records.retain(|r| r["type"] == family);
            }
            if let Some(search) = p["search"].as_str() {
                records.retain(|r| r.to_string().contains(search));
            }
            records.sort_by_key(|r| r["id"].to_string());
            let digest = configuration_hash(&records);
            require(
                p["snapshot_digest"].as_str().is_none_or(|d| d == digest),
                "列表已变化，请重新分页",
            )?;
            let offset = p["offset"].as_u64().unwrap_or(0) as usize;
            let limit = p["limit"].as_u64().unwrap_or(32).clamp(1, 100) as usize;
            Ok(
                json!({"kind":kind,"records":records.iter().skip(offset).take(limit).map(summary).collect::<Vec<_>>(),"total":records.len(),"offset":offset,"next_offset":if offset+limit<records.len(){Some(offset+limit)}else{None},"snapshot_digest":digest,"complete":offset+limit>=records.len()}),
            )
        }
        "project.record.read" | "configuration.read" => {
            let kind = if method == "configuration.read" {
                "governance"
            } else {
                p["kind"].as_str().unwrap_or("")
            };
            let id = text(p, "id")?;
            let record = row(s, kind, project, &id)?;
            let pointer = p["pointer"].as_str().unwrap_or("");
            let value = record
                .pointer(pointer)
                .ok_or_else(|| err("not_found", "记录字段不存在"))?;
            let mut result = chunk(value, p)?;
            result["record_ref"] = json!({"kind":kind,"id":id,"revision":record["revision"],"content_hash":record["content_hash"],"pointer":pointer});
            Ok(result)
        }
        "project.artifact.read" => {
            let id = text(p, "id")?;
            let artifact = s
                .artifacts
                .iter()
                .find(|a| a.id == id)
                .ok_or_else(|| err("not_found", "项目没有此产物引用"))?;
            let body = artifacts.read(artifact)?;
            let text = String::from_utf8(body)
                .map_err(|_| err("unsupported", "二进制产物需要专用查看器"))?;
            let mut result = chunk(&json!(text), p)?;
            result["artifact_ref"] = json!({"id":artifact.id,"sha256":artifact.sha256});
            Ok(result)
        }
        "project.resources" => {
            let actual = runtime_facts;
            chunk(
                &json!({"drivers":driver_capabilities(),"runtime_facts":actual,"configurations":s.governance.iter().filter(|r|["harness","sandbox","model","model_provider","permission_binding","permission_profile"].contains(&r.r#type.as_str())).map(|r|json!({"reference":r.id,"type":r.r#type,"content_hash":r.content_hash})).collect::<Vec<_>>()}),
                p,
            )
        }
        "configuration.usage" => Ok(
            json!({"reference":text(p,"id")?,"users":configuration_usage(s,&text(p,"id")?)?,"identity_users":configuration_identity_usage(s,&text(p,"id")?)?}),
        ),
        _ => Err(err("method_not_found", "未知经理查询")),
    }
}

#[cfg(test)]
mod read_contract_tests {
    use super::*;
    use crate::governance::record;
    #[test]
    fn direct_records_preserve_family_shape_visibility_redaction_and_numeric_ids() {
        let mut state = ProjectState::default();
        state.projects.push(Project {
            id: "p".into(),
            title: "project".into(),
            workspace: String::new(),
            workspace_definition: None,
            connection: None,
            execution_mode: "live".into(),
            concurrency: 1,
            revision: 1,
        });
        state.contexts.push(Context {
            id: "history".into(),
            owner_id: "p".into(),
            content: "unrelated-history".repeat(10000),
            revision: 1,
        });
        state.events.push(Event {
            id: 7,
            target: "p".into(),
            kind: "test".into(),
            detail: "event".into(),
            time: 1,
        });
        for scope in [
            Scope::project("p"),
            Scope::project("other"),
            Scope::global(),
        ] {
            state.governance.push(record("manager_note","note".into(),scope,"note".into(),1,None,json!({"public":"value","api_key":"private-canary","nested":{"authorization":"private-canary"}}),false));
        }
        let encoded = serde_json::to_value(&state).unwrap();
        for kind in record_kinds() {
            let mut expected = encoded
                .get(*kind)
                .or_else(|| encoded["extension_tables"].get(*kind))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if *kind == "governance" {
                expected
                    .retain(|r| visible(&state, &serde_json::from_value(r.clone()).unwrap(), "p"));
            }
            for r in &mut expected {
                sanitize(r);
            }
            assert_eq!(rows(&state, kind, "p").unwrap(), expected, "{kind}");
            assert_eq!(
                row_count(&state, kind, "p").unwrap(),
                expected.len(),
                "{kind}"
            );
            for r in expected {
                let id = r["id"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| r["id"].to_string());
                assert_eq!(row(&state, kind, "p", &id).unwrap(), r, "{kind}: {id}");
            }
        }
        let hidden = &state.governance[1].id;
        assert!(row(&state, "governance", "p", hidden).is_err());
        assert!(row(&state, "events", "p", "007").is_err());
        let selected = row(&state, "governance", "p", &state.governance[0].id).unwrap();
        assert!(!selected.to_string().contains("private-canary"));
        assert!(row_count(&state, "unregistered", "p").is_err());
    }
    #[test]
    fn record_chunks_keep_exact_redacted_digest_and_utf8_boundaries() {
        let value = json!({"body":"示例😀".repeat(2000),"secret":"redacted-value"});
        let mut body = String::new();
        let mut offset = 0;
        let mut digest = Value::Null;
        loop {
            let mut p = json!({"offset":offset,"max_bytes":1024});
            if !digest.is_null() {
                p["value_digest"] = digest.clone();
            }
            let page = chunk(&value, &p).unwrap();
            digest = page["value_digest"].clone();
            body.push_str(page["value_chunk"].as_str().unwrap());
            if let Some(next) = page["next_offset"].as_u64() {
                offset = next;
            } else {
                break;
            }
        }
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), value);
        assert!(chunk(&value, &json!({"value_digest":"stale"})).is_err());
    }
}
