//! Diagnostic snapshots explain one action. They are never authority to execute it.
use crate::*;

#[derive(Debug, Copy, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Gap {
    Extension,
    Package,
    Configuration,
    Role,
    Credential,
    Image,
    Lease,
    Reconciliation,
}
impl Gap {
    pub(crate) fn remedy(self) -> (&'static str, &'static str) {
        match self {
            Self::Extension => ("host_admin", "install_extension"),
            Self::Package => ("package_author", "check_declaration_and_version"),
            Self::Configuration => ("project_operator", "review_project_selection"),
            Self::Role => ("project_operator", "review_role_capability"),
            Self::Credential => ("credential_owner", "configure_provider"),
            Self::Image => ("host_admin", "verify_runtime"),
            Self::Lease => ("coordinator", "refresh_execution_authority"),
            Self::Reconciliation => ("package_author", "provide_observation"),
        }
    }
    pub(super) fn explain(self, error: Error, scope: Value) -> Error {
        let (owner, action) = self.remedy();
        let time = now();
        error.with_context("execution_preflight",json!({"gap":self,"owner":owner,"action":action,
            "scope":scope,"checked_at":time,"valid_until":time.saturating_add(30_000),"grants_authority":false}))
    }
}

impl Engine {
    /// Inspect the frozen configuration of a tool before runtime allocation. A positive
    /// answer still requires a current worker lease, runtime and original command.
    pub fn platform_preflight(
        &self,
        req: &PlatformToolRequest,
        expected: Option<&Value>,
    ) -> Result<Value> {
        let name = &req.definition.qualified_name;
        let project = &req.project_id;
        let group =
            crate::handler_registry::registered_group_of_handler(name).map(|g| g.reference());
        let domain = self.domain_reader.as_deref();
        let mut binding = json!({"project_id":project,"extension":group,
            "tool_ref":req.definition_ref,"operation":name,"execution_id":req.execution_id,
            "instance_id":req.instance_id,"input_digest":configuration_hash(&req.arguments),
            "permissions":configuration_hash(&req.permissions)});
        let package_error = |error| Gap::Package.explain(error, binding.clone());
        let package = if group.is_some() || req.definition.implementation == "domain" {
            domain
                .map(|d| d.project_package_revision(project))
                .transpose()
                .map_err(package_error)?
                .flatten()
        } else {
            None
        };
        let mut gaps = Vec::new();
        if req.definition.implementation == "platform" && !crate::handler_known(name) {
            gaps.push(Gap::Extension);
        }
        if let (Some(d), Some(g)) = (domain, group.as_deref())
            && (package.as_ref().is_none_or(|(digest, _)| digest.is_empty())
                || !d.extension_enabled(project, g).map_err(package_error)?)
        {
            gaps.push(Gap::Package);
        }
        binding["package"] = json!(package);
        if self.store.project_id().is_some_and(|id| id != *project) || req.definition_ref.is_none()
        {
            gaps.push(Gap::Configuration);
        }
        if let Some(caller) = &req.caller {
            let row =
                crate::platform_facts::one(self.store.as_ref(), "session", &caller.session_id)?;
            let session: Session = serde_json::from_value(self.store.restore_runtime_value(
                row.value.as_ref().ok_or_else(|| {
                    Gap::Lease.explain(err("revision_conflict", "原会话不存在"), binding.clone())
                })?,
            )?)
            .map_err(|e| err("storage", e.to_string()))?;
            let config = session
                .runtime_binding
                .as_ref()
                .and_then(|b| b.agent_configuration.as_ref());
            binding["agent_revision_id"] = json!(config.map(|a| &a.agent_revision_id));
            binding["session_id"] = json!(caller.session_id);
            binding["turn_id"] = json!(caller.turn_id);
            if req.definition_ref.as_ref() != Some(&caller.tool_ref)
                || !config
                    .and_then(|a| a.integration_lock.as_ref())
                    .is_some_and(|lock| {
                        lock.platform_tools
                            .iter()
                            .chain(&lock.domain_tools)
                            .any(|r| {
                                r.id == caller.tool_ref
                                    && r.decode::<ToolDefinition>()
                                        .is_ok_and(|t| json!(t) == json!(req.definition))
                            })
                    })
            {
                gaps.push(Gap::Role);
            }
            if let Err(error) = self.platform_caller_guards(caller) {
                if error.code != "revision_conflict" {
                    return Err(error);
                }
                gaps.push(Gap::Lease);
            }
        }
        if req.execution_id.is_empty() {
            gaps.push(Gap::Reconciliation);
        }
        let runtime = req.runtime.as_ref().map(configuration_hash);
        if let Some(previous) = expected
            && previous["binding"] != binding
        {
            gaps.push(if previous["binding"]["package"] != binding["package"] {
                Gap::Package
            } else {
                Gap::Configuration
            });
        }
        if let Some(digest) = expected.and_then(|v| v["runtime_digest"].as_str())
            && Some(digest) != runtime.as_deref()
        {
            gaps.push(Gap::Image);
        }
        gaps.dedup();
        let time = now();
        let report = json!({"stage":"configuration","binding":binding,"gaps":gaps,"checked_at":time,"valid_until":time.saturating_add(30_000),
            "runtime_digest":runtime,
            "reconciliation_ref":format!("platform-effect:{}",req.execution_id),"grants_authority":false});
        if let Some(gap) = gaps.first() {
            let code = match gap {
                Gap::Extension | Gap::Package => "extension_unavailable",
                Gap::Role => "tool_not_authorized",
                Gap::Lease => "revision_conflict",
                _ => "configuration_required",
            };
            return Err(gap.explain(
                err(code, "平台调用预检失败，须核对原项目、扩展及执行授权"),
                report,
            ));
        }
        Ok(report)
    }
}
