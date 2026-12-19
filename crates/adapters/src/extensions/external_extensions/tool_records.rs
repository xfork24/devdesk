//! What a signed manifest may declare about its handlers: tool semantics and the tool
//! records that let a domain package and its Agents call them.
use super::*;
use devdesk_core::{ConfigurationBundle, ReconciliationKind, read_configuration_bundle};

const MAX_TOOLS: usize = 64;

/// The manifest's own names for the engine's recovery classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalReconciliation {
    #[default]
    None,
    StatePublication,
    OpenDelivery,
    FinalizeDelivery,
    RemotePublish,
}

impl ExternalReconciliation {
    pub(super) fn is_none(&self) -> bool {
        *self == Self::None
    }
}

impl From<ExternalReconciliation> for ReconciliationKind {
    fn from(value: ExternalReconciliation) -> Self {
        match value {
            ExternalReconciliation::None => Self::None,
            ExternalReconciliation::StatePublication => Self::StatePublication,
            ExternalReconciliation::OpenDelivery => Self::DeliveryStart,
            ExternalReconciliation::FinalizeDelivery => Self::DeliveryFinalize,
            ExternalReconciliation::RemotePublish => Self::RemotePublish,
        }
    }
}

/// A tool record the extension publishes for one of its handlers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalToolSpec {
    pub identity: String,
    pub revision: u32,
    pub name: String,
    pub handler: String,
    pub input_schema: Value,
    #[serde(default = "object_schema")]
    pub output_schema: Value,
}

fn object_schema() -> Value {
    json!({"type":"object"})
}

/// Semantics for one handler, as the signed manifest declares them. The two strings of
/// `optional_when_input_field_null` outlive the registration, so they are leaked; the number
/// of registrations is bounded by `MAX_EXTERNAL_EXTENSIONS` and by upgrades.
pub(super) fn semantics(handler: &ExternalHandlerSpec, network: bool) -> ToolSemantics {
    let mut semantics = if handler.read_only {
        ToolSemantics::read_only()
    } else {
        ToolSemantics::standard()
    };
    semantics.requires_network = network;
    semantics.requires_runtime_lease = handler.requires_runtime_lease;
    semantics.reconciliation = handler.reconciliation.into();
    semantics.optional_when_input_field_null =
        handler
            .optional_when_input_field_null
            .as_ref()
            .map(|[port, field]| {
                let leak = |text: &String| &*Box::leak(text.clone().into_boxed_str());
                (leak(port), leak(field))
            });
    semantics
}

pub(super) fn validate(manifest: &ExternalExtensionManifest) -> Result<()> {
    let owner = format!("{}-", manifest.id.replace('.', "-"));
    require(
        manifest.tools.len() <= MAX_TOOLS,
        "外部扩展声明的工具记录数量超出上限",
    )?;
    let mut seen = BTreeSet::new();
    for tool in &manifest.tools {
        require(
            is_ext_ident(&tool.identity) && tool.identity.starts_with(&owner) && tool.revision >= 1,
            format!(
                "外部扩展工具记录 {} 必须以 {owner} 开头并带正修订号",
                tool.identity
            ),
        )?;
        require(
            seen.insert((&tool.identity, tool.revision)),
            "外部扩展工具记录重复",
        )?;
        require(
            manifest
                .handlers
                .iter()
                .any(|handler| handler.name == tool.handler),
            format!(
                "外部扩展工具记录 {} 指向未声明的处理器 {}",
                tool.identity, tool.handler
            ),
        )?;
        require(
            tool.input_schema.is_object()
                && tool.output_schema.is_object()
                && !tool.name.trim().is_empty(),
            "外部扩展工具记录需要名称以及对象形状的输入、输出模式",
        )?;
    }
    for handler in &manifest.handlers {
        require(
            handler
                .timeout_secs
                .is_none_or(|secs| (1..=600).contains(&secs)),
            "外部扩展处理器超时须在 1 到 600 秒之间",
        )?;
        require(
            !(handler.writes_materials && handler.read_only),
            "只读处理器不能写出材料",
        )?;
        if let Some([port, field]) = &handler.optional_when_input_field_null {
            require(
                is_ext_ident(port) && is_ext_ident(field),
                "optional_when_input_field_null 只接受端口名和字段名",
            )?;
        }
    }
    Ok(())
}

/// The configuration bundle the manifest's tool records form, or none when it declares none.
pub(super) fn bundle(manifest: &ExternalExtensionManifest) -> Result<Option<ConfigurationBundle>> {
    if manifest.tools.is_empty() {
        return Ok(None);
    }
    let mut files = BTreeMap::new();
    let mut paths = Vec::new();
    let mut usage = serde_json::Map::new();
    for tool in &manifest.tools {
        let path = format!("tools/{}-v{}.json", tool.identity, tool.revision);
        let record = json!({
            "type":"tool","identity":tool.identity,"revision":tool.revision,
            "name":tool.name,"scope":"global",
            "data":{
                "qualified_name":tool.handler,"implementation":"platform",
                "input_schema":tool.input_schema,"output_schema":tool.output_schema,
                "capabilities":[]
            }
        });
        files.insert(path.clone(), record.to_string());
        usage.insert(format!("{}:{}", tool.identity, tool.revision), json!([]));
        paths.push(path);
    }
    files.insert(
        "manifest.json".into(),
        json!({
            "schema_version":1,
            "bundle_version":format!("external-{}-{}", manifest.id, manifest.version),
            "types":{"tool":paths},
            "defaults":"defaults.json","usage_index":"reference-usage.json"
        })
        .to_string(),
    );
    files.insert("defaults.json".into(), "{}".into());
    files.insert(
        "reference-usage.json".into(),
        json!({"schema_version":1,"references":usage}).to_string(),
    );
    read_configuration_bundle(|path| {
        files
            .get(path)
            .map(String::as_str)
            .ok_or_else(|| err("invalid_template", format!("缺少外部扩展资源 {path}")))
    })
    .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(extra: Value) -> ExternalExtensionManifest {
        let mut base = json!({
            "format":1,"id":"acme.notes","version":1,"executable":"bin/x",
            "executable_sha256":"0".repeat(64),
            "handlers":[{"name":"acme.notes.summarize"}]
        });
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    fn tool(identity: &str, handler: &str) -> Value {
        json!({"identity":identity,"revision":1,"name":"Summarize","handler":handler,
            "input_schema":{"type":"object"}})
    }

    #[test]
    fn tool_records_must_live_under_the_extension_and_name_its_handlers() {
        let ok = manifest(json!({"tools":[tool("acme-notes-tool-a", "acme.notes.summarize")]}));
        validate(&ok).unwrap();
        for bad in [
            tool("other-tool-a", "acme.notes.summarize"),
            tool("acme-notes-tool-a", "acme.notes.missing"),
        ] {
            assert!(validate(&manifest(json!({"tools":[bad]}))).is_err());
        }
        let twice = tool("acme-notes-tool-a", "acme.notes.summarize");
        assert!(validate(&manifest(json!({"tools":[twice.clone(), twice]}))).is_err());
    }

    #[test]
    fn a_manifest_without_tools_publishes_no_bundle_and_one_with_tools_publishes_them() {
        assert!(bundle(&manifest(json!({}))).unwrap().is_none());
        let with = manifest(json!({"tools":[tool("acme-notes-tool-a", "acme.notes.summarize")]}));
        let bundle = bundle(&with).unwrap().unwrap();
        assert_eq!(bundle.entries.len(), 1);
        assert_eq!(
            bundle.entries[0].data["qualified_name"],
            "acme.notes.summarize"
        );
        assert_eq!(bundle.entries[0].data["implementation"], "platform");
    }

    #[test]
    fn declared_semantics_reach_the_handler_descriptor() {
        let m = manifest(json!({"handlers":[{
            "name":"acme.notes.summarize","read_only":true,"requires_runtime_lease":true,
            "reconciliation":"remote_publish",
            "optional_when_input_field_null":["notes","body"]
        }]}));
        let semantics = semantics(&m.handlers[0], false);
        assert!(semantics.read_only_agent_call && semantics.requires_runtime_lease);
        assert_eq!(semantics.reconciliation, ReconciliationKind::RemotePublish);
        assert_eq!(
            semantics.optional_when_input_field_null,
            Some(("notes", "body"))
        );
        let plain = super::semantics(&manifest(json!({})).handlers[0], true);
        assert!(plain.requires_network && plain.reconciliation == ReconciliationKind::None);
    }

    #[test]
    fn a_manifest_written_before_these_fields_keeps_its_review_digest() {
        let old = json!({"name":"acme.notes.summarize","read_only":false,"requires_network":false});
        let spec: ExternalHandlerSpec = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(serde_json::to_value(&spec).unwrap(), old);
    }

    #[test]
    fn handler_timeouts_stay_within_bounds() {
        for secs in [0, 601] {
            let m =
                manifest(json!({"handlers":[{"name":"acme.notes.summarize","timeout_secs":secs}]}));
            assert!(validate(&m).is_err(), "{secs}");
        }
        let m = manifest(json!({"handlers":[{"name":"acme.notes.summarize","timeout_secs":600}]}));
        validate(&m).unwrap();
    }

    #[test]
    fn a_read_only_handler_cannot_write_materials() {
        let bad = manifest(
            json!({"handlers":[{"name":"acme.notes.summarize","read_only":true,"writes_materials":true}]}),
        );
        assert!(validate(&bad).is_err());
        let ok =
            manifest(json!({"handlers":[{"name":"acme.notes.summarize","writes_materials":true}]}));
        validate(&ok).unwrap();
    }
}
