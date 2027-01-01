//! Canonical source revisions and transient execution views.
use crate::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SourceDefinition {
    pub r#type: String,
    pub identity: String,
    pub revision: u64,
    pub name: String,
    pub scope: Scope,
    #[serde(flatten)]
    pub refs: References,
    pub data: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ImprovementAsset {
    Workflow,
    Skill,
    Platform,
}

impl ImprovementAsset {
    /// Targets supported by the improvement protocol across all roles.
    pub const SUPPORTED: [Self; 3] = [Self::Workflow, Self::Skill, Self::Platform];
}

/// A Capability declares which improvement protocol and asset types it offers.
/// Project policy still supplies the allowed target, evaluation and adoption authority.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ImprovementCapability {
    pub schema_version: u64,
    pub targets: Vec<ImprovementAsset>,
}

impl ImprovementCapability {
    pub const SCHEMA_VERSION: u64 = 1;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapabilityData {
    improvement: Option<ImprovementCapability>,
}

pub fn improvement_capability(data: &Value) -> Result<Option<ImprovementCapability>> {
    require(
        data.get("improvement").is_none_or(Value::is_object),
        "自我改进 Capability 声明必须是对象",
    )?;
    let body: CapabilityData = serde_json::from_value(data.clone())
        .map_err(|error| err("invalid_source", error.to_string()))?;
    if let Some(improvement) = &body.improvement {
        require(
            improvement.schema_version == ImprovementCapability::SCHEMA_VERSION
                && !improvement.targets.is_empty()
                && improvement
                    .targets
                    .iter()
                    .enumerate()
                    .all(|(index, target)| !improvement.targets[..index].contains(target)),
            "自我改进 Capability 需要受支持的协议版本及不重复的改进对象",
        )?;
    }
    Ok(body.improvement)
}

pub fn source_reference(identity: &str, revision: u64) -> Result<String> {
    require(
        !identity.is_empty()
            && identity
                .chars()
                .all(|c| !c.is_whitespace() && !c.is_control())
            && revision > 0,
        "源定义需要明确的 identity 和正整数 revision",
    )?;
    Ok(format!("{identity}:{revision}"))
}

pub fn parse_source_reference(reference: &str) -> Result<(&str, u64)> {
    let (identity, revision) = reference
        .rsplit_once(':')
        .ok_or_else(|| err("invalid_reference", "引用必须为 identity:revision"))?;
    let revision = revision
        .parse::<u64>()
        .map_err(|_| err("invalid_reference", "引用修订必须为正整数"))?;
    require(
        source_reference(identity, revision)? == reference,
        "引用必须使用规范的 identity:revision",
    )?;
    Ok((identity, revision))
}

impl SourceDefinition {
    pub fn into_record(self) -> Result<ConfigurationRecord> {
        require(!self.name.trim().is_empty(), "配置名称不能为空")?;
        validate_source_data(&self.r#type, &self.refs, &self.data)?;
        let id = source_reference(&self.identity, self.revision)?;
        Ok(ConfigurationRecord {
            id,
            r#type: self.r#type,
            definition_id: self.identity,
            scope: self.scope,
            name: self.name,
            version: self.revision,
            supersedes: None,
            content_hash: content_digest(&self.refs, &self.data),
            refs: self.refs,
            data: self.data,
            immutable: true,
            revision: 1,
            created_at: 0,
        })
    }
}

/// Flattened references must stay within the type's allowlist and use canonical
/// `identity:revision` strings; lists never repeat a revision.
pub fn validate_references(kind: &str, refs: &References) -> Result<()> {
    let allowed = reference_fields(kind);
    require(
        refs.keys().all(|key| allowed.contains(&key.as_str())),
        "引用字段不属于该定义类型",
    )?;
    for (key, value) in refs {
        let list = [
            "skills",
            "tools",
            "spec_refs",
            "role_refs",
            "model_providers",
            "root_workflow_refs",
        ]
        .contains(&key.as_str());
        require(
            if list {
                value.is_array()
            } else {
                value.is_string()
            },
            format!("{key} 引用形状不匹配"),
        )?;
        match value {
            Value::String(reference) => {
                parse_source_reference(reference)?;
            }
            Value::Array(items) => {
                let mut seen = std::collections::BTreeSet::new();
                for item in items {
                    let reference = item
                        .as_str()
                        .ok_or_else(|| err("invalid_source", format!("{key} 引用必须为字符串")))?;
                    parse_source_reference(reference)?;
                    require(seen.insert(reference), format!("{key} 引用不得重复"))?;
                }
            }
            _ => {
                return Err(err(
                    "invalid_source",
                    format!("{key} 引用必须为字符串或列表"),
                ));
            }
        }
    }
    Ok(())
}

pub fn validate_source_data(kind: &str, refs: &References, data: &Value) -> Result<()> {
    require(
        ![
            "permission_context",
            "runtime_resource",
            "orchestration_policy",
        ]
        .contains(&kind),
        "此独立配置类型已移除",
    )?;
    let invalid = |e: serde_json::Error| err("invalid_source", e.to_string());
    validate_references(kind, refs)?;
    match kind {
        "agent" => {
            agent_rsi(data, refs)?;
            reference_id(refs, "role_ref")?;
            reference_id(refs, "capability_ref")?;
        }
        "capability" => {
            improvement_capability(data)?;
            reference_list(refs, "skills")?;
            reference_list(refs, "tools")?;
            reference_id(refs, "model_ref")?;
            reference_id(refs, "harness_ref")?;
        }
        "permission_profile" => {
            require(
                data.as_object().is_some_and(|v| {
                    v.keys()
                        .all(|k| ["schema_version", "target_kind", "policy"].contains(&k.as_str()))
                }),
                "权限正文不能重复身份或修订元数据",
            )?;
        }
        "model_provider" => {
            let p: ProviderFacts = serde_json::from_value(data.clone()).map_err(invalid)?;
            require(
                data["models"].as_array().is_none_or(|m| m.is_empty()),
                "模型容量属于 Harness 目录，不在服务商源中声明",
            )?;
            p.validate()?;
        }
        "model_catalog" => {
            let catalog: ModelCatalogDefinition =
                serde_json::from_value(data.clone()).map_err(invalid)?;
            catalog.validate()?;
        }
        "standard" => {
            let standard: ConfiguredStandard =
                serde_json::from_value(data.clone()).map_err(invalid)?;
            standard.validate()?;
            let roots = reference_list(refs, "root_workflow_refs")?;
            require(!roots.is_empty(), "Standard 需要至少一个 Workflow 入口")?;
            if let Some(entry) = refs.get("default_workflow_ref") {
                require(
                    roots.iter().any(|r| Some(r.as_str()) == entry.as_str()),
                    "Standard 默认入口必须是声明的根 Workflow",
                )?;
            }
        }
        "workflow" => {
            for step in data["steps"].as_array().into_iter().flatten() {
                require(
                    step["access"].as_object().is_none_or(|access| {
                        access.keys().all(|k| {
                            [
                                "workspace_input",
                                "working_directory",
                                "workspace_input_internal",
                                "delivery_input_references",
                            ]
                            .contains(&k.as_str())
                        })
                    }),
                    "Workflow 只描述任务上下文；读写及工具授权必须放在 Permission",
                )?;
            }
        }
        _ => {}
    }
    Ok(())
}

impl ConfigurationRecord {
    pub fn source(&self) -> SourceDefinition {
        SourceDefinition {
            r#type: self.r#type.clone(),
            identity: self.definition_id.clone(),
            revision: self.version,
            name: self.name.clone(),
            scope: self.scope.clone(),
            refs: self.refs.clone(),
            data: self.data.clone(),
        }
    }
}

impl ProjectState {
    pub fn resolve_agent(&self, reference: &str) -> Result<AgentComposition> {
        self.resolve_agent_with_runtime(reference, None)
    }

    /// Resolves an Agent composition and applies an optional runtime `(harness_ref, model_ref)`
    /// binding override so a single Role/Agent definition can execute on any compatible
    /// Harness/Model pair without generating static Cartesian-product Agent/Capability records.
    pub fn resolve_agent_with_runtime(
        &self,
        reference: &str,
        runtime: Option<&AgentRuntimeBinding>,
    ) -> Result<AgentComposition> {
        let record = self.configuration(reference)?;
        require(record.r#type == "agent", "需要 Agent 源修订")?;
        self.validate_agent_rsi(&record.data, &record.refs, &record.scope)?;
        let role_reference = reference_id(&record.refs, "role_ref")?;
        let capability_reference = reference_id(&record.refs, "capability_ref")?;
        let role = self.configuration(&role_reference)?;
        let capability = self.configuration(&capability_reference)?;
        require(
            role.r#type == "role" && capability.r#type == "capability",
            "Agent 引用类型不匹配",
        )?;
        if capability.refs.contains_key("role_refs") {
            require(
                reference_list(&capability.refs, "role_refs")?
                    .iter()
                    .any(|reference| {
                        parse_source_reference(reference)
                            .is_ok_and(|(identity, _)| identity == role.definition_id)
                    }),
                "Capability 不适用于所选 Role",
            )?;
        }
        let role_data: RoleDefinition = role.decode()?;
        let mut model_ref = reference_id(&capability.refs, "model_ref")?;
        let mut harness_ref = reference_id(&capability.refs, "harness_ref")?;
        let mut tools = reference_list(&capability.refs, "tools")?;
        if let Some(binding) = runtime {
            if let Some(override_model) = &binding.model_ref {
                let model = self.configuration(override_model)?;
                require(
                    model.r#type == "model",
                    "运行时绑定 model_ref 必须指向 Model",
                )?;
                model_ref = model.id.clone();
            }
            if let Some(override_harness) = &binding.harness_ref {
                let harness = self.configuration(override_harness)?;
                require(
                    harness.r#type == "harness",
                    "运行时绑定 harness_ref 必须指向 Harness",
                )?;
                if harness.id != harness_ref {
                    let target_provider = harness.data["provider"].as_str().unwrap_or("");
                    let replacement_native = self
                        .governance
                        .iter()
                        .filter(|r| {
                            r.r#type == "tool"
                                && r.data["implementation"] == "harness.native"
                                && r.data["harness_provider"].as_str().unwrap_or("codex")
                                    == target_provider
                        })
                        .max_by_key(|r| r.version)
                        .map(|r| r.id.clone());
                    let mut swapped = false;
                    for tool_id in &mut tools {
                        let is_harness_native = self.configuration(tool_id).is_ok_and(|t| {
                            t.r#type == "tool" && t.data["implementation"] == "harness.native"
                        });
                        if is_harness_native && let Some(next_native) = &replacement_native {
                            *tool_id = next_native.clone();
                            swapped = true;
                        }
                    }
                    if !swapped
                        && let Some(next_native) = replacement_native
                        && !tools.contains(&next_native)
                    {
                        tools.push(next_native);
                    }
                    harness_ref = harness.id.clone();
                }
            }
        }
        Ok(AgentComposition {
            role_ref: Some(role_reference),
            capability_ref: Some(capability_reference),
            role: role.definition_id.clone(),
            instructions: role_data.instructions,
            model_ref,
            harness_ref,
            skills: reference_list(&capability.refs, "skills")?,
            tools,
            spec_refs: capability
                .refs
                .get("spec_refs")
                .map(|_| reference_list(&capability.refs, "spec_refs"))
                .transpose()?
                .unwrap_or_default(),
            runtime_override: runtime
                .filter(|b| b.harness_ref.is_some() || b.model_ref.is_some())
                .cloned(),
        })
    }

    /// These vectors are request-local indexes, never independent definitions.
    pub fn refresh_configuration_views(&mut self) -> Result<()> {
        self.definitions.clear();
        self.harnesses.clear();
        self.sandboxes.clear();
        // Every Agent looks up its own record, its role and its capability.
        self.governance.build_index();
        for r in &self.governance {
            match r.r#type.as_str() {
                "skill" => self.definitions.push(Definition {
                    id: r.id.clone(),
                    family: "skill".into(),
                    name: r.name.clone(),
                    version: r.version,
                    supersedes: r.supersedes.clone(),
                    body: r.data["body"].as_str().unwrap_or("").into(),
                    agent_profile: None,
                }),
                "agent" => {
                    let a = match self.resolve_agent(&r.id) {
                        Ok(agent) => agent,
                        Err(error)
                            if error.code == "not_found"
                                && r.scope.is_global()
                                && self.missing_packaged_agent_sources(r) =>
                        {
                            continue;
                        }
                        Err(error) => return Err(error),
                    };
                    self.definitions.push(Definition {
                        id: r.id.clone(),
                        family: "agent".into(),
                        name: r.name.clone(),
                        version: r.version,
                        supersedes: r.supersedes.clone(),
                        body: a.instructions,
                        agent_profile: Some(AgentProfile {
                            role: a.role,
                            skill_revisions: a.skills,
                        }),
                    });
                }
                "harness" => {
                    let h: HarnessDefinition = r.decode()?;
                    self.harnesses.push(Harness {
                        id: r.id.clone(),
                        provider: h.provider,
                        version: h.runtime_version,
                        capabilities: h.capabilities,
                        origin: Origin::External,
                        permission: None,
                    });
                }
                "sandbox" => {
                    let b: SandboxDefinition = r.decode()?;
                    self.sandboxes.push(Sandbox {
                        id: r.id.clone(),
                        provider: b.provider,
                        version: b.enforcement,
                        platform: "linux".into(),
                        image: None,
                        network: true,
                        origin: Origin::External,
                        permission: None,
                    });
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn missing_packaged_agent_sources(&self, agent: &ConfigurationRecord) -> bool {
        // Global Agent sources can refer to immutable revisions supplied only by a domain
        // package. Keep the source record and build its profile once that catalog is composed.
        let mut missing = ["role_ref", "capability_ref"]
            .into_iter()
            .filter_map(|field| agent.refs.get(field).and_then(Value::as_str))
            .filter(|reference| self.configuration(reference).is_err())
            .peekable();
        missing.peek().is_some()
            && missing.all(|reference| {
                parse_source_reference(reference).is_ok_and(|(identity, _)| identity.contains('.'))
            })
    }
}

impl ProjectState {
    pub fn resolve_workflow(&self, reference: &str) -> Result<WorkflowDefinition> {
        let r = self.configuration(reference)?;
        self.resolve_workflow_source(r)
    }
    pub fn resolve_workflow_source(&self, r: &ConfigurationRecord) -> Result<WorkflowDefinition> {
        let mut doc: WorkflowDefinition = r.decode()?;
        for step in &mut doc.steps {
            if let Some(id) = &step.harness_permission_ref {
                let profile = self.configuration(id)?.permission_profile()?;
                let (write, read) = profile_workspace_access(&profile);
                step.access.writable_paths = write;
                step.access.read_only_paths = read;
                step.access.tool_refs = profile.policy.tool_refs.unwrap_or_default();
            }
        }
        Ok(doc)
    }
}

#[cfg(test)]
mod envelope_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn flattened_references_validate_shape_payload_and_content_digest() {
        let source = serde_json::json!({"type":"capability","identity":"cap","revision":1,"name":"Cap","scope":"global","harness_ref":"h:1","model_ref":"m:1","skills":[],"tools":["t:1"],"data":{}});
        let decode = |value| {
            serde_json::from_value::<SourceDefinition>(value)
                .unwrap()
                .into_record()
        };
        let record = decode(source.clone()).unwrap();
        assert_eq!(
            record.source(),
            serde_json::from_value::<SourceDefinition>(source.clone()).unwrap()
        );
        assert_eq!(
            ConfigurationRecord::from_storage(record.to_storage()).unwrap(),
            record
        );
        let mut changed = source.clone();
        changed["model_ref"] = json!("m:2");
        assert_ne!(record.content_hash, decode(changed).unwrap().content_hash);
        for (key, value) in [
            ("model_ref", json!(["m:1"])),
            ("skills", json!("s:1")),
            ("tools", json!(["t:1", "t:1"])),
            ("tools", json!(["t:0"])),
            ("role_ref", json!("r:1")),
            ("data", json!({"model_ref":"m:2"})),
        ] {
            let mut invalid = source.clone();
            invalid[key] = value;
            assert!(decode(invalid).is_err(), "accepted invalid {key}");
        }
    }

    #[test]
    fn improvement_capability_supports_explicit_targets_and_legacy_capabilities() {
        assert!(improvement_capability(&json!({})).unwrap().is_none());
        let data = json!({"improvement": {"schema_version": 1, "targets": ["workflow", "skill", "platform"]}});
        assert_eq!(
            improvement_capability(&data).unwrap().unwrap().targets,
            [
                ImprovementAsset::Workflow,
                ImprovementAsset::Skill,
                ImprovementAsset::Platform
            ]
        );
        for invalid in [
            json!(null),
            json!({"schema_version": 2, "targets": ["skill"]}),
            json!({"schema_version": 1, "targets": []}),
            json!({"schema_version": 1, "targets": ["skill", "skill"]}),
            json!({"schema_version": 1, "targets": ["deployment"]}),
        ] {
            assert!(improvement_capability(&json!({"improvement": invalid})).is_err());
        }
    }

    #[test]
    fn scope_encoding_rejects_malformed_locators_and_preserves_visibility() {
        for scope in [
            "",
            "project:",
            "feature:p",
            "project:p:extra",
            "feature:p:",
            "project:has space",
        ] {
            assert!(
                serde_json::from_value::<Scope>(json!(scope)).is_err(),
                "accepted {scope}"
            );
        }
        let project: Scope = serde_json::from_value(json!("project:p")).unwrap();
        let other: Scope = serde_json::from_value(json!("project:other")).unwrap();
        assert!(Scope::global().visible_from(&project));
        assert!(project.visible_from(&project));
        assert!(!project.visible_from(&other));
        assert!(serde_json::from_value::<Scope>(json!("feature:p:f")).is_err());
        assert_eq!(project.project_id(), Some("p"));
    }
}
