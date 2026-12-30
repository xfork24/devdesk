use super::*;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub(super) format: u32,
    pub(super) id: String,
    pub(super) version: String,
    /// The package name people read in the workbench; the id stays the key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) description: Option<String>,
    pub(super) domain_protocol: u32,
    #[serde(default)]
    pub(super) requires: devdesk_core::domain_protocol::Requires,
    pub(super) files: BTreeMap<String, String>,
    pub(super) runtime: Option<Runtime>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) services: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) businesses: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) source: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) upgrade: Option<Value>,
    pub(super) ui: Option<Ui>,
    pub(super) entity_types: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) integration_templates: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) extensions: BTreeMap<String, Extension>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Runtime {
    pub(super) entry: String,
    pub(super) handlers: BTreeMap<String, Handler>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) project_connection: Option<String>,
}

/// What a package binds to one extension group: its handlers on the group's hooks,
/// and files in the collections the group names.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Extension {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) handlers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) resources: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Handler {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) input_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) output_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) core: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) core_selection: Option<Value>,
    /// The entities a handler with the `domain.entities` input reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) entities: Option<devdesk_core::EntitySelection>,
    /// The handler's own module (`services/<service>/handler.mjs`); it runs in a
    /// worker of its own. Without one the handler runs from `runtime.entry`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) entry: Option<String>,
}

impl Runtime {
    /// The module a handler runs from.
    pub(super) fn entry_of<'a>(&'a self, handler: &'a Handler) -> &'a str {
        handler.entry.as_deref().unwrap_or(&self.entry)
    }

    /// Every module of the runtime with the handlers it must export, in order.
    pub(super) fn entries(&self) -> BTreeMap<&str, Vec<&str>> {
        let mut entries: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (name, handler) in &self.handlers {
            entries
                .entry(self.entry_of(handler))
                .or_default()
                .push(name.as_str());
        }
        entries
    }
}

/// The project store a handler reads the kernel input `domain.entities` from.
pub type EntitySource<'a> = &'a Arc<dyn devdesk_core::ProjectStore>;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Ui {
    pub(super) contributions: String,
    pub(super) targets: Vec<Target>,
    /// The prefix every class selector of the package's stylesheets carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) style_prefix: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Target {
    pub(super) renderer: String,
    /// The major version of the Web SDK the target was written for.
    pub(super) sdk: u32,
    /// The Web Core release whose component kit the target uses, as `major.minor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) kit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) isolation: Option<UiIsolation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) styles: Vec<String>,
    pub(super) bindings: Vec<Binding>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum UiIsolation {
    Inline,
    Iframe,
}

pub struct SandboxBinding {
    pub entry: String,
    pub export: String,
    pub styles: Vec<String>,
    pub rpc: Vec<String>,
    pub services: Vec<Value>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    pub(super) contribution: String,
    pub(super) entry: String,
    pub(super) export: String,
    /// The page the workbench opens when the domain is entered.
    #[serde(default)]
    pub(super) home: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Contribution {
    pub(super) id: String,
    pub(super) title: String,
    pub(super) kind: String,
    pub(super) context: String,
    pub(super) query: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) projection: bool,
    pub(super) fields: Vec<Field>,
    #[serde(default)]
    pub(super) inputs: Vec<Field>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Field {
    pub(super) key: String,
    pub(super) label: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EntityType {
    pub(super) name: String,
    pub(super) schema: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) indexes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) artifact_fields: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) workflows: BTreeMap<Id, EntityWorkflow>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) relations: BTreeMap<String, DomainRelation>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EntityWorkflow {
    pub(super) input: String,
    pub(super) outputs: BTreeMap<String, Id>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) owner_relations: BTreeMap<String, Vec<String>>,
}

pub struct WorkflowPackage<'a> {
    pub digest: &'a str,
    pub sources: &'a [ConfigurationRecord],
    pub role_agent_bindings: &'a BTreeMap<Id, Id>,
    pub entity_bindings: BTreeMap<Id, DomainWorkflowBinding>,
}

pub(crate) fn experience_domains(root: &Path) -> Result<(BTreeMap<Id, String>, BTreeSet<String>)> {
    let path = root.join("domain-packages.sqlite3");
    if !path.exists() {
        return Ok((BTreeMap::new(), BTreeSet::new()));
    }
    reject_symlink(&path)?;
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(storage)?;
    let enabled = {
        let mut query = db
            .prepare("SELECT domain_id FROM enabled_domains")
            .map_err(storage)?;
        query
            .query_map([], |row| row.get(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<BTreeSet<String>>>()
            .map_err(storage)?
    };
    let mut query = db
        .prepare(
            "SELECT d.project, coalesce(p.id, ':' || d.digest) FROM domain_projects d
                  LEFT JOIN domain_package_identities p ON p.digest=d.digest",
        )
        .map_err(storage)?;
    let projects = query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(storage)?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()
        .map_err(storage)?;
    Ok((projects, enabled))
}

pub fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn is_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 140
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && value.as_bytes()[0].is_ascii_alphanumeric()
}

pub fn safe_path(value: &str) -> bool {
    value.len() <= 256 && value.split('/').all(is_identifier)
}

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn invalid(message: impl Into<String>) -> Error {
    err("invalid_domain_package", message)
}

pub(super) fn embedded_schema(text: &str) -> jsonschema::Validator {
    let schema = serde_json::from_str(text).expect("domain schema JSON");
    jsonschema::options()
        .offline()
        .build(&schema)
        .expect("valid embedded domain schema")
}

/// The parts of a manifest a delegation contract fixes (`id`, `businesses`,
/// `services`, `requires`), checked against the same manifest schema the SDK
/// and the Host apply to the delivered package. A contract whose fixed parts
/// this refuses could never be delivered, so it is refused when it is signed.
/// The (effect, target) pairs a service worker's `business` effect can run.
pub const SERVICE_OPERATIONS: [(&str, &str); 8] = [
    ("intake", "domain.entity.put"),
    ("start", "domain.workflow.start"),
    ("status", "domain.preflight"),
    ("status", "query.domain.extension_targets"),
    ("status", "query.workflow_instance"),
    ("track", "domain.entity.put"),
    ("state_get", "query.domain.entity"),
    ("state_put", "domain.entity.put"),
];

/// Same state binding contract at design lint and archive admission. Only
/// archive admission has the file contents to verify declaration membership.
pub(super) fn state_binding_issue(package: &str, name: &str, op: &Value) -> Option<String> {
    let (kind, rpc) = match op["effect"].as_str()? {
        "state_get" => ("query", "query.domain.entity"),
        "state_put" => ("command", "domain.entity.put"),
        _ => return None,
    };
    let reference = op["fixed"]["type_ref"].as_str().unwrap_or_default();
    let valid = reference.split_once(':').is_some_and(|(id, version)| {
        is_identifier(id)
            && id
                .strip_prefix(package)
                .and_then(|s| s.strip_prefix('.'))
                .is_some_and(|local| !local.is_empty())
            && !version.is_empty()
            && version.len() <= 10
            && !version.starts_with('0')
            && version.bytes().all(|b| b.is_ascii_digit())
    });
    (op["kind"] != kind || op["target"] != rpc || !valid).then(|| format!(
        "/services/operations/{name} 需要 {kind}/{rpc}，fixed.type_ref={reference:?} 必须是实体文件中已声明的本包完整类型，例如 {package}.batch:1。读取和写入引用同一个键。"
    ))
}

pub fn manifest_part_issues(part: &Value) -> Vec<String> {
    static PART: std::sync::LazyLock<jsonschema::Validator> = std::sync::LazyLock::new(|| {
        let root: Value = serde_json::from_str(include_str!(
            "../../../../schemas/domain-package.schema.json"
        ))
        .expect("domain schema JSON");
        let fixed = &root["properties"];
        let schema = json!({"$defs": root["$defs"], "type": "object", "properties": {
            "id": fixed["id"], "businesses": fixed["businesses"],
            "services": fixed["services"], "requires": fixed["requires"]}});
        jsonschema::options()
            .offline()
            .build(&schema)
            .expect("valid manifest part schema")
    });
    let mut issues: Vec<String> = PART
        .iter_errors(part)
        .map(|e| format!("{} {}", e.instance_path().as_str(), e))
        .collect();
    // The SDK build and package install refuse an operation whose target is
    // not a declared RPC; refuse it here too, where a signed contract is made.
    let declared: Vec<&str> = part["requires"]["rpc"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    for service in part["services"].as_array().into_iter().flatten() {
        for (name, op) in service["operations"].as_object().into_iter().flatten() {
            let target = op["target"].as_str().unwrap_or_default();
            if let Some(issue) =
                state_binding_issue(part["id"].as_str().unwrap_or_default(), name, op)
            {
                issues.push(issue);
            }
            // What a service worker's business effect can run: the Host
            // executes exactly these (effect, target) pairs and refuses others.
            let effect = op["effect"].as_str().unwrap_or_default();
            if declared.contains(&target) && !SERVICE_OPERATIONS.contains(&(effect, target)) {
                issues.push(format!(
                    "/services/operations/{name} 的 effect {effect:?} 与 target {target} 不是平台可执行的服务操作。可用组合：{}。\
                     跨请求状态的读取写 \"effect\":\"state_get\"（target query.domain.entity），写入写 \"effect\":\"state_put\"（target domain.entity.put）",
                    SERVICE_OPERATIONS
                        .iter()
                        .map(|(e, t)| format!("{e}/{t}"))
                        .collect::<Vec<_>>()
                        .join("、")
                ));
            }
            if target.starts_with("service.") || !declared.contains(&target) {
                issues.push(format!(
                    "/services/operations/{name} 的 target {target} 不是 requires.rpc 中声明的平台能力。\
                     operations 是以操作名为键的对象，每个键只放一个操作对象，不能放数组或嵌套实体表。跨请求状态用 {{\"kind\":\"query\",\"target\":\"query.domain.entity\",\"effect\":\"state_get\",\"fixed\":{{\"type_ref\":\"<本包对象类型>\"}}}} 读取、\
                     {{\"kind\":\"command\",\"target\":\"domain.entity.put\",\"effect\":\"state_put\",\"fixed\":{{\"type_ref\":\"<本包对象类型>\"}}}} 写入，并把这两个 RPC 写进 requires.rpc"
                ));
            }
        }
    }
    issues
}

pub(super) static MANIFEST_SCHEMA: std::sync::LazyLock<jsonschema::Validator> =
    std::sync::LazyLock::new(|| {
        embedded_schema(include_str!(
            "../../../../schemas/domain-package.schema.json"
        ))
    });
pub(super) static CONTRIBUTIONS_SCHEMA: std::sync::LazyLock<jsonschema::Validator> =
    std::sync::LazyLock::new(|| {
        embedded_schema(include_str!(
            "../../../../schemas/domain-contributions.schema.json"
        ))
    });
pub(super) static ENTITY_TYPES_SCHEMA: std::sync::LazyLock<jsonschema::Validator> =
    std::sync::LazyLock::new(|| {
        embedded_schema(include_str!(
            "../../../../schemas/domain-entity-types.schema.json"
        ))
    });
pub(super) static INTEGRATION_TEMPLATES_SCHEMA: std::sync::LazyLock<jsonschema::Validator> =
    std::sync::LazyLock::new(|| {
        embedded_schema(include_str!(
            "../../../../schemas/domain-integration-templates.schema.json"
        ))
    });
// A package's configuration bundle is a bundle of the same kind as the factory's.
pub(super) static CONFIGURATION_MANIFEST_SCHEMA: std::sync::LazyLock<jsonschema::Validator> =
    std::sync::LazyLock::new(|| {
        embedded_schema(include_str!(
            "../../../../schemas/template-manifest.schema.json"
        ))
    });

pub(super) fn decode_contract<T: serde::de::DeserializeOwned>(
    validator: &jsonschema::Validator,
    bytes: &[u8],
) -> Result<T> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| invalid("领域文件不是有效 JSON"))?;
    if !validator.is_valid(&value) {
        return Err(invalid("领域文件不符合发布的 Schema"));
    }
    serde_json::from_value(value).map_err(|_| invalid("领域文件无法解码"))
}

fn contract_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

// Follow *schema* segments only. In particular, instance paths can contain
// arbitrary customer identifiers and validation messages can contain values.
fn exchange_detail(schema: &Value, error: &jsonschema::ValidationError<'_>) -> Option<String> {
    use jsonschema::error::ValidationErrorKind;
    let (parent, _) = error.schema_path().as_str().rsplit_once('/')?;
    let mut location = String::from("$");
    let mut parts = parent.split('/').skip(1);
    while let Some(part) = parts.next() {
        match part {
            "properties" => {
                let key = parts.next().filter(|s| contract_key(s))?;
                location.push('.');
                location.push_str(key);
            }
            "items" => location.push_str("[]"),
            _ => return None,
        }
        if location.len() > 256 {
            return None;
        }
    }
    let detail = match error.kind() {
        ValidationErrorKind::Required { .. } => {
            let object = error.instance().as_object()?;
            let missing: Vec<_> = schema
                .pointer(parent)?
                .get("required")?
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .filter(|key| contract_key(key) && !object.contains_key(*key))
                .collect();
            if missing.is_empty() {
                return None;
            }
            format!("，{location} 缺少必填字段 {}", missing.join("、"))
        }
        ValidationErrorKind::MaxLength { limit } => {
            format!("，{location} 最多 {limit} 个字符")
        }
        ValidationErrorKind::MinLength { limit } => {
            format!("，{location} 至少 {limit} 个字符")
        }
        ValidationErrorKind::Minimum { limit } => format!("，{location} 不能小于 {limit}"),
        ValidationErrorKind::Maximum { limit } => format!("，{location} 不能大于 {limit}"),
        ValidationErrorKind::MaxItems { limit } => format!("，{location} 最多 {limit} 项"),
        ValidationErrorKind::MinItems { limit } => format!("，{location} 至少 {limit} 项"),
        ValidationErrorKind::AdditionalProperties { .. } => {
            // The undeclared name is the caller's data; the declared ones are the contract's.
            let declared: Vec<_> = schema
                .pointer(parent)
                .and_then(|object| object["properties"].as_object())
                .into_iter()
                .flat_map(|properties| properties.keys())
                .map(String::as_str)
                .filter(|key| contract_key(key))
                .collect();
            if declared.is_empty() {
                format!("，{location} 包含契约未声明的字段")
            } else {
                format!(
                    "，{location} 包含契约未声明的字段。可用字段为 {}",
                    declared.join("、")
                )
            }
        }
        ValidationErrorKind::Type { .. } => {
            let expected = schema.pointer(parent)?.get("type")?.as_str()?;
            if !matches!(
                expected,
                "string" | "integer" | "number" | "array" | "object" | "boolean" | "null"
            ) {
                return None;
            }
            format!("，{location} 的类型必须为 {expected}")
        }
        ValidationErrorKind::Enum { options } => {
            let options = options.as_array()?.iter().map(Value::to_string);
            format!(
                "，{location} 只能是 {}",
                options.collect::<Vec<_>>().join("、")
            )
        }
        // A field that allows several forms (e.g. text or an object): name it,
        // since the inner reason (length, undeclared field) is not reported.
        ValidationErrorKind::OneOfNotValid { .. } | ValidationErrorKind::AnyOf { .. } => {
            format!("，{location} 不符合允许的任一形式（检查长度上限、类型和未声明的字段）")
        }
        _ => return None,
    };
    Some(detail)
}

pub(super) fn exchange_validator(schema: &Value) -> Result<jsonschema::Validator> {
    jsonschema::options()
        .should_validate_formats(schema["x-devdesk-formats"] == true)
        .offline()
        .build(schema)
        .map_err(|_| invalid("领域处理器 Schema 不可用"))
}

pub(super) fn validate_exchange(schema: Option<&Value>, value: &Value) -> Result<()> {
    if let Some(schema) = schema {
        let validator = exchange_validator(schema)?;
        // Every field that does not fit, each once: a missing field is one error per name and
        // a list item one error per item, but they read the same.
        let mut details: Vec<String> = Vec::new();
        let mut refused = false;
        for error in validator.iter_errors(value) {
            refused = true;
            let detail = exchange_detail(schema, &error).unwrap_or_default();
            let detail = detail.trim_start_matches('，').to_owned();
            if !detail.is_empty() && !details.contains(&detail) {
                details.push(detail);
            }
        }
        if refused {
            let found = if details.is_empty() {
                String::new()
            } else {
                format!("，{}", details.join("；"))
            };
            return Err(err(
                "domain_contract",
                format!("调用输入或结果与领域处理器合同不符{found}"),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchange_lists_missing_reference_fields_and_caps_without_customer_data() {
        let schema = json!({"properties":{
            "materials":{"type":"array","maxItems":2,"items":{
                "required":["material_id","project_id","revision","name","size","media_type","purpose"]
            }},
            "model_ref":{"type":"string","maxLength":512}
        }});
        let message = |input: Value| {
            validate_exchange(Some(&schema), &input)
                .unwrap_err()
                .message
        };
        let missing = message(json!({"materials":[{"material_id":"customer-private"}]}));
        assert!(missing.contains(
            "$.materials[] 缺少必填字段 project_id、revision、name、size、media_type、purpose"
        ));
        assert!(!missing.contains("customer-private"));
        let too_long = message(json!({"model_ref":"私".repeat(514)}));
        assert!(too_long.contains("$.model_ref 最多 512 个字符"));
        assert!(!too_long.contains('私'));
        assert!(
            message(json!({"model_ref":["private"]})).contains("$.model_ref 的类型必须为 string")
        );
        assert!(validate_exchange(Some(&schema), &json!({"model_ref":"合".repeat(512)})).is_ok());
        assert!(message(json!({"materials":[1,2,3]})).contains("$.materials 最多 2 项"));
        // One refusal names every field that does not fit, each once.
        let both = message(json!({"model_ref":7,"materials":[{},{}]}));
        assert!(both.contains("$.model_ref 的类型必须为 string"), "{both}");
        assert_eq!(
            both.matches("$.materials[] 缺少必填字段").count(),
            1,
            "{both}"
        );
        let listed = json!({"properties":{"item":{"enum":["bolt","nut"]}}});
        let other = validate_exchange(Some(&listed), &json!({"item":"customer-private"}));
        let other = other.unwrap_err().message;
        assert!(other.contains("$.item 只能是 \"bolt\"、\"nut\""));
        assert!(!other.contains("customer-private"));
        assert!(exchange_validator(&json!({"type":"strng"})).is_err());
    }

    #[test]
    fn a_contract_operation_must_call_a_declared_platform_rpc() {
        let op = |target: &str, effect: &str, kind: &str| json!({"kind":kind,"target":target,"effect":effect,"fixed":{"type_ref":"pkg.seq:1"}});
        let part = |ops: Value, rpc: Value| {
            json!({"id":"pkg","requires":{"rpc":rpc},"services":[{"id":"pkg.s","version":1,
                "title":"t","handler":"pkg.h","modes":["none"],"input_schema":{"type":"object"},
                "operations":ops}]})
        };
        let invented = part(
            json!({"daily_sequence.get":{"kind":"query","target":"daily_sequence.get"}}),
            json!(["query.workspace"]),
        );
        let issues = manifest_part_issues(&invented);
        assert!(
            issues
                .iter()
                .any(|i| i.contains("daily_sequence.get") && i.contains("state_get")),
            "{issues:?}"
        );
        let state = part(
            json!({"seq_get":op("query.domain.entity","state_get","query"),
                   "seq_put":op("domain.entity.put","state_put","command")}),
            json!(["query.domain.entity", "domain.entity.put"]),
        );
        assert!(
            manifest_part_issues(&state).is_empty(),
            "{:?}",
            manifest_part_issues(&state)
        );
        for invalid in [
            "seq",
            "seq:1",
            "pkg.seq",
            "other.seq:1",
            "pkg.seq:0",
            "pkg.seq:01",
        ] {
            let mut draft = state.clone();
            draft["services"][0]["operations"]["seq_get"]["fixed"]["type_ref"] = json!(invalid);
            let errors = manifest_part_issues(&draft);
            assert!(
                errors
                    .iter()
                    .any(|e| e.contains("seq_get") && e.contains("fixed.type_ref")),
                "{errors:?}"
            );
        }
        // A declared RPC without the effect the Host runs it under is refused too.
        let bare = part(
            json!({"seq_get":{"kind":"query","target":"query.domain.entity","fixed":{"type_ref":"pkg.seq:1"}}}),
            json!(["query.domain.entity"]),
        );
        let issues = manifest_part_issues(&bare);
        assert!(
            issues
                .iter()
                .any(|i| i.contains("seq_get") && i.contains("state_get")),
            "{issues:?}"
        );
    }

    #[test]
    fn exchange_names_a_field_that_fits_none_of_its_forms() {
        let schema = json!({"type":"object","properties":{"implementation_context":{"oneOf":[
            {"type":"string","maxLength":4},
            {"type":"object","additionalProperties":false,"properties":{"instructions":{"type":"string","maxLength":4}}}]}}});
        let failure = validate_exchange(
            Some(&schema),
            &json!({"implementation_context":{"instructions":"too long"}}),
        )
        .unwrap_err();
        assert!(
            failure
                .message
                .contains("$.implementation_context 不符合允许的任一形式"),
            "{}",
            failure.message
        );
    }

    #[test]
    fn exchange_keeps_arbitrary_instance_keys_and_unsafe_schema_keys_private() {
        for schema in [
            json!({"additionalProperties":{"maxLength":1}}),
            json!({"additionalProperties":false}),
            json!({"properties":{"private-key":{"maxLength":1}}}),
            json!({"required":["private-key"]}),
        ] {
            let input = if schema.get("required").is_some() {
                json!({})
            } else {
                json!({"private-key":"private-value"})
            };
            let failure = validate_exchange(Some(&schema), &input).unwrap_err();
            assert_eq!(failure.code, "domain_contract");
            assert!(!failure.message.contains("private"));
        }
    }
}
