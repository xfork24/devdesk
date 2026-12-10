//! Installed domain bundles and the active generation, scoped to one dataset.
use super::*;
use devdesk_core::{DomainOutputBinding, DomainRelation, DomainWorkflowBinding};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Cursor, Read},
    sync::{Arc, Mutex, RwLock},
};
use uuid::Uuid;

pub mod signature;
mod storage;
pub mod wasm_worker;
pub mod worker;
pub(crate) use storage::{externally_stored_projects, project_storage_root};
pub use worker::limits as worker_limits;

pub const MAX_ARCHIVE: usize = 2 * 1024 * 1024;
pub const DOMAIN_STORAGE_UNAVAILABLE: &str = "domain_storage_unavailable";
const MAX_EXPANDED: u64 = 8 * 1024 * 1024;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: u32,
    id: String,
    version: String,
    domain_protocol: u32,
    #[serde(default)]
    requires: devdesk_core::domain_protocol::Requires,
    files: BTreeMap<String, String>,
    runtime: Option<Runtime>,
    ui: Option<Ui>,
    entity_types: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    integration_templates: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    extensions: BTreeMap<String, Extension>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Runtime {
    entry: String,
    handlers: BTreeMap<String, Handler>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_connection: Option<String>,
}

/// What a package binds to one extension group: its handlers on the group's hooks,
/// and files in the collections the group names.
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Extension {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    handlers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    resources: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Handler {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    input_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    core: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    core_selection: Option<Value>,
    /// The entities a handler with the `domain.entities` input reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    entities: Option<devdesk_core::EntitySelection>,
}

/// The project store a handler reads the kernel input `domain.entities` from.
pub type EntitySource<'a> = &'a Arc<dyn devdesk_core::ProjectStore>;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Ui {
    contributions: String,
    targets: Vec<Target>,
    /// The prefix every class selector of the package's stylesheets carries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    style_prefix: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Target {
    renderer: String,
    /// The major version of the Web SDK the target was written for.
    sdk: u32,
    /// The Web Core release whose component kit the target uses, as `major.minor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    isolation: Option<UiIsolation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    styles: Vec<String>,
    bindings: Vec<Binding>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum UiIsolation {
    Inline,
    Iframe,
}

pub struct SandboxBinding {
    pub entry: String,
    pub export: String,
    pub styles: Vec<String>,
    pub rpc: Vec<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    contribution: String,
    entry: String,
    export: String,
    /// The page the workbench opens when the domain is entered.
    #[serde(default)]
    home: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Contribution {
    id: String,
    title: String,
    kind: String,
    context: String,
    query: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    projection: bool,
    fields: Vec<Field>,
    #[serde(default)]
    inputs: Vec<Field>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Field {
    key: String,
    label: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct EntityType {
    name: String,
    schema: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    indexes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    artifact_fields: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    workflows: BTreeMap<Id, EntityWorkflow>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    relations: BTreeMap<String, DomainRelation>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct EntityWorkflow {
    input: String,
    outputs: BTreeMap<String, Id>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    owner_relations: BTreeMap<String, Vec<String>>,
}

pub struct WorkflowPackage<'a> {
    pub digest: &'a str,
    pub sources: &'a [ConfigurationRecord],
    pub role_agent_bindings: &'a BTreeMap<Id, Id>,
    pub entity_bindings: BTreeMap<Id, DomainWorkflowBinding>,
}

pub(super) fn experience_domains(root: &Path) -> Result<(BTreeMap<Id, String>, BTreeSet<String>)> {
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

fn is_identifier(value: &str) -> bool {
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

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn invalid(message: impl Into<String>) -> Error {
    err("invalid_domain_package", message)
}

fn embedded_schema(text: &str) -> jsonschema::Validator {
    let schema = serde_json::from_str(text).expect("domain schema JSON");
    jsonschema::options()
        .offline()
        .build(&schema)
        .expect("valid embedded domain schema")
}

static MANIFEST_SCHEMA: std::sync::LazyLock<jsonschema::Validator> =
    std::sync::LazyLock::new(|| {
        embedded_schema(include_str!("../../../schemas/domain-package.schema.json"))
    });
static CONTRIBUTIONS_SCHEMA: std::sync::LazyLock<jsonschema::Validator> =
    std::sync::LazyLock::new(|| {
        embedded_schema(include_str!(
            "../../../schemas/domain-contributions.schema.json"
        ))
    });
static ENTITY_TYPES_SCHEMA: std::sync::LazyLock<jsonschema::Validator> =
    std::sync::LazyLock::new(|| {
        embedded_schema(include_str!(
            "../../../schemas/domain-entity-types.schema.json"
        ))
    });
static INTEGRATION_TEMPLATES_SCHEMA: std::sync::LazyLock<jsonschema::Validator> =
    std::sync::LazyLock::new(|| {
        embedded_schema(include_str!(
            "../../../schemas/domain-integration-templates.schema.json"
        ))
    });
// A package's configuration bundle is a bundle of the same kind as the factory's.
static CONFIGURATION_MANIFEST_SCHEMA: std::sync::LazyLock<jsonschema::Validator> =
    std::sync::LazyLock::new(|| {
        embedded_schema(include_str!(
            "../../../schemas/template-manifest.schema.json"
        ))
    });

fn decode_contract<T: serde::de::DeserializeOwned>(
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

fn validate_exchange(schema: Option<&Value>, value: &Value) -> Result<()> {
    if let Some(schema) = schema {
        let validator = jsonschema::options()
            .offline()
            .build(schema)
            .map_err(|_| invalid("领域处理器 Schema 不可用"))?;
        if !validator.is_valid(value) {
            return Err(err("domain_contract", "调用输入或结果与领域处理器合同不符"));
        }
    }
    Ok(())
}

struct Package {
    digest: String,
    manifest: Manifest,
    files: BTreeMap<String, Vec<u8>>,
    contributions: Vec<Contribution>,
    sources: Arc<[ConfigurationRecord]>,
    automation_sources: Arc<BTreeSet<Id>>,
    role_agent_bindings: BTreeMap<Id, Id>,
    agent_workflows: BTreeSet<Id>,
    defaults: Value,
    entity_types: BTreeMap<String, EntityType>,
    integration_templates: BTreeMap<String, devdesk_domain::IntegrationTemplate>,
    verified_signature: signature::SignatureReport,
}

impl Package {
    fn execution_sources(&self) -> Result<Vec<ConfigurationRecord>> {
        let mut sources = self.sources.to_vec();
        sources.extend(extension_tools(&self.manifest.requires.extensions)?);
        Ok(sources)
    }

    // A display update may add new source revisions, but cannot change or remove
    // anything an existing execution can use. Extension packages still require
    // the normal quiescence check because they may bind additional project state.
    fn retains_active_contract(&self, previous: &Self) -> bool {
        let presentation = |path: &str| {
            path.starts_with("ui/")
                || matches!(
                    path,
                    "configurations/manifest.json"
                        | "configurations/defaults.json"
                        | "configurations/usage.json"
                )
        };
        self.manifest.id == previous.manifest.id
            && self.manifest.extensions.is_empty()
            && previous.manifest.extensions.is_empty()
            && self.manifest.requires.extensions.is_empty()
            && previous.manifest.requires.extensions.is_empty()
            && self.manifest.entity_types == previous.manifest.entity_types
            && json!(self.manifest.runtime) == json!(previous.manifest.runtime)
            && previous.manifest.files.iter().all(|(path, digest)| {
                presentation(path) || self.manifest.files.get(path) == Some(digest)
            })
            && self.manifest.files.keys().all(|path| {
                presentation(path)
                    || path.starts_with("configurations/")
                    || previous.manifest.files.contains_key(path)
            })
    }

    fn read(bytes: &[u8], installed_root: Option<&Path>) -> Result<Self> {
        if bytes.len() > MAX_ARCHIVE {
            return Err(invalid("领域 ZIP 超出大小限制"));
        }
        let mut zip =
            zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| invalid("无效的领域 ZIP"))?;
        require(zip.len() <= 512, "领域 ZIP 文件数超出限制")?;
        let mut files = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut remaining = MAX_EXPANDED;
        for index in 0..zip.len() {
            let entry = zip
                .by_index(index)
                .map_err(|_| invalid("无法读取 ZIP 项"))?;
            let name = entry.name().to_owned();
            let normalized = name.trim_end_matches('/');
            if !safe_path(normalized)
                || !seen.insert(normalized.to_owned())
                || entry
                    .unix_mode()
                    .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000 | 0o040000))
            {
                return Err(invalid("领域 ZIP 只允许普通文件和规范路径"));
            }
            if entry.is_dir() {
                continue;
            }
            let mut body = Vec::new();
            entry
                .take(remaining + 1)
                .read_to_end(&mut body)
                .map_err(|_| invalid("ZIP 解压失败"))?;
            let size = body.len() as u64;
            if size > remaining || files.insert(name, body).is_some() {
                return Err(invalid("领域 ZIP 解压超限或包含重复路径"));
            }
            remaining -= size;
        }
        if files.keys().any(|name| {
            name.match_indices('/')
                .any(|(end, _)| files.contains_key(&name[..end]))
        }) {
            return Err(invalid("ZIP 文件与目录路径冲突"));
        }
        // Always verify embedded Ed25519 signature (if present) BEFORE stripping manifest.json
        // and domain.sig.json so any single-byte tamper is unconditionally rejected.
        let verified_signature = signature::verify_package_signature(&files, &[])?;
        files.remove(signature::SIGNATURE_FILE);
        let data = files
            .remove("manifest.json")
            .ok_or_else(|| invalid("缺少领域清单"))?;
        // The format and protocol are answered before any schema runs, so a package
        // written for another generation learns what this Host speaks.
        let declared: Value =
            serde_json::from_slice(&data).map_err(|_| invalid("领域清单不是有效 JSON"))?;
        let number =
            |value: &Value| u32::try_from(value.as_u64().unwrap_or(u64::MAX)).unwrap_or(u32::MAX);
        devdesk_core::domain_protocol::Capabilities::current().admit(
            number(&declared["format"]),
            number(&declared["domain_protocol"]),
        )?;
        // A kernel input is a name in the capability catalog; an input this Host does not
        // have is reported by name, not as a schema violation.
        for (handler, declared) in declared["runtime"]["handlers"]
            .as_object()
            .into_iter()
            .flatten()
        {
            if let Some(input) = declared.get("core").and_then(Value::as_str)
                && !devdesk_core::extensions::core_input_known(input)
            {
                return Err(err(
                    "handler_unsupported",
                    format!("处理器 {handler} 使用本 Host 没有的内核输入 {input}"),
                ));
            }
        }
        let manifest: Manifest = decode_contract(&MANIFEST_SCHEMA, &data)?;
        if !is_identifier(&manifest.id) || !is_identifier(&manifest.version) {
            return Err(invalid("领域包标识不受支持"));
        }
        if manifest.files.len() != files.len()
            || manifest
                .files
                .iter()
                .any(|(path, hash)| files.get(path).is_none_or(|bytes| digest(bytes) != *hash))
        {
            return Err(invalid("领域文件与清单摘要不符"));
        }
        let prefix = format!("{}.", manifest.id);
        let mut entity_types: BTreeMap<String, EntityType> = BTreeMap::new();
        if let Some(path) = &manifest.entity_types {
            entity_types = decode_contract(
                &ENTITY_TYPES_SCHEMA,
                files
                    .get(path)
                    .ok_or_else(|| invalid("领域对象类型文件缺失"))?,
            )?;
            for (reference, entity) in &entity_types {
                require(
                    reference.starts_with(&prefix) && !entity.name.trim().is_empty(),
                    "领域对象类型需要本包命名空间和有效名称",
                )?;
                require(
                    entity.relations.iter().all(|(name, rule)| {
                        is_identifier(name)
                            && rule.min_items <= rule.max_items
                            && entity_types.contains_key(&rule.target)
                    }),
                    "领域对象关系引用了无效类型或基数",
                )?;
                require(
                    entity.indexes.len() <= 8
                        && entity.indexes.iter().collect::<BTreeSet<_>>().len()
                            == entity.indexes.len()
                        && entity
                            .indexes
                            .iter()
                            .all(|field| is_identifier(field) && field.len() <= 64),
                    "领域对象索引字段最多声明 8 个不重复的有效字段名",
                )?;
                require(
                    entity.artifact_fields.len() <= 8
                        && entity.artifact_fields.iter().collect::<BTreeSet<_>>().len()
                            == entity.artifact_fields.len()
                        && entity
                            .artifact_fields
                            .iter()
                            .all(|field| is_identifier(field) && field.len() <= 64),
                    "领域对象文件字段最多声明 8 个不重复的有效字段名",
                )?;
                jsonschema::options()
                    .offline()
                    .build(&entity.schema)
                    .map_err(|_| invalid("领域对象 Schema 不可用"))?;
            }
        }
        if let Some(runtime) = &manifest.runtime
            && (!runtime.entry.starts_with("runtime/")
                || !(runtime.entry.ends_with(".mjs") || runtime.entry.ends_with(".wasm"))
                || !files.contains_key(&runtime.entry)
                || runtime.handlers.is_empty()
                || runtime
                    .handlers
                    .keys()
                    .any(|name| !is_identifier(name) || !name.starts_with(&prefix)))
        {
            return Err(invalid("领域运行入口或处理器无效"));
        }
        if let Some(runtime) = &manifest.runtime {
            if let Some(handler) = &runtime.project_connection {
                require(
                    runtime.handlers.get(handler).is_some_and(|handler| {
                        handler.core.is_none()
                            && handler.input_schema.is_some()
                            && handler.output_schema.is_some()
                    }),
                    "领域项目接入需要声明输入输出的纯处理器",
                )?;
            }
            // Each kernel input has the one selection that describes it, and no other.
            for handler in runtime.handlers.values() {
                match (
                    handler.core.as_deref(),
                    &handler.core_selection,
                    &handler.entities,
                ) {
                    (Some("domain.entities"), None, Some(selection)) => {
                        selection.validate()?;
                        if selection
                            .types
                            .iter()
                            .any(|kind| !entity_types.contains_key(kind))
                        {
                            return Err(invalid("领域处理器读取的对象类型没有在本包声明"));
                        }
                    }
                    (Some(input), Some(selection), None)
                        if input != "domain.entities"
                            && devdesk_core::core_input_requires_selection(input) =>
                    {
                        devdesk_core::validate_core_input_selection(input, selection)?
                    }
                    (Some(input), None, None)
                        if input != "domain.entities"
                            && devdesk_core::extensions::core_input_known(input)
                            && !devdesk_core::core_input_requires_selection(input) => {}
                    (None, None, None) => {}
                    (Some(input), _, _) if !devdesk_core::extensions::core_input_known(input) => {
                        return Err(invalid(format!("未知的内核输入：{input}")));
                    }
                    _ => {
                        return Err(invalid("内核输入需要与它对应的选择声明：快照或领域对象"));
                    }
                }
            }
            for schema in runtime
                .handlers
                .values()
                .flat_map(|h| [&h.input_schema, &h.output_schema])
                .flatten()
            {
                jsonschema::options()
                    .offline()
                    .build(schema)
                    .map_err(|_| invalid("领域处理器 Schema 不可用"))?;
            }
        }
        for (reference, extension) in &manifest.extensions {
            let group = devdesk_core::extensions::extension_group(reference)
                .ok_or_else(|| invalid("领域包声明了未知的扩展组"))?;
            for (name, handler) in &extension.handlers {
                let declared = group
                    .hook(name)
                    .ok_or_else(|| invalid("扩展组没有声明这个钩子"))?;
                require(
                    manifest
                        .runtime
                        .as_ref()
                        .and_then(|runtime| runtime.handlers.get(handler))
                        .is_some_and(|handler| {
                            handler.input_schema.is_some()
                                && handler.output_schema.is_some()
                                && handler.core.as_deref() == declared.core.as_deref()
                        }),
                    "领域钩子需要声明输入输出的处理器，并使用该钩子要求的内核输入",
                )?;
            }
            for (collection, entries) in &extension.resources {
                require(
                    group.resources.iter().any(|name| name == collection),
                    "扩展组没有声明这个资源集合",
                )?;
                for path in entries.values() {
                    require(
                        path.starts_with("runtime/")
                            && files.get(path).is_some_and(|body| {
                                !body.is_empty()
                                    && body.len() <= 64 * 1024
                                    && std::str::from_utf8(body).is_ok()
                            }),
                        "扩展资源需要 runtime/ 下的有界文本文件",
                    )?;
                }
            }
        }
        let mut contributions: Vec<Contribution> = vec![];
        if let Some(ui) = &manifest.ui {
            contributions = decode_contract(
                &CONTRIBUTIONS_SCHEMA,
                files
                    .get(&ui.contributions)
                    .ok_or_else(|| invalid("领域界面声明缺失"))?,
            )?;
            let mut ids = BTreeSet::new();
            for contribution in &contributions {
                if !is_identifier(&contribution.id)
                    || !contribution.id.starts_with(&prefix)
                    || !ids.insert(contribution.id.as_str())
                    || contribution.title.trim().is_empty()
                    || if contribution.projection {
                        !contribution.query.starts_with("query.")
                            || !is_identifier(&contribution.query)
                            || contribution.context != "project"
                    } else {
                        manifest
                            .runtime
                            .as_ref()
                            .is_none_or(|r| !r.handlers.contains_key(&contribution.query))
                    }
                {
                    return Err(invalid("领域界面引用了无效的贡献或处理器"));
                }
            }
            let mut targets = BTreeSet::new();
            for target in &ui.targets {
                require(
                    target
                        .bindings
                        .iter()
                        .filter(|binding| binding.home)
                        .count()
                        <= 1,
                    "领域呈现目标最多标记一个首页",
                )?;
                let mut bindings = BTreeSet::new();
                if !is_identifier(&target.renderer)
                    || !targets.insert(&target.renderer)
                    || target.sdk == 0
                    || target.styles.iter().any(|style| {
                        target.renderer != "web.react"
                            || !style.starts_with("ui/web/")
                            || !style.ends_with(".css")
                            || !files.contains_key(style)
                    })
                    || target.bindings.iter().any(|binding| {
                        !ids.contains(binding.contribution.as_str())
                            || !bindings.insert(&binding.contribution)
                            || !binding.entry.starts_with("ui/")
                            || !files.contains_key(&binding.entry)
                            || !is_identifier(&binding.export)
                    })
                {
                    return Err(invalid("领域呈现入口无效"));
                }
            }
        }
        if let Some(body) = files.get("configurations/manifest.json") {
            let value: Value =
                serde_json::from_slice(body).map_err(|_| invalid("领域配置包清单不是有效 JSON"))?;
            if !CONFIGURATION_MANIFEST_SCHEMA.is_valid(&value) {
                return Err(invalid("领域配置包清单不符合出厂资源使用的 Schema"));
            }
        }
        let (sources, defaults, configuration) =
            if files.contains_key("configurations/manifest.json") {
                let bundle = factory_bundle::read_bundle(|path| {
                    files
                        .get(&format!("configurations/{path}"))
                        .and_then(|body| std::str::from_utf8(body).ok())
                        .ok_or_else(|| invalid("领域源文件缺失或编码无效"))
                })?;
                check_extension_references(&bundle.entries, &manifest.requires.extensions)?;
                let provided = provided_sources(&manifest)?;
                let configuration = match devdesk_core::validate_domain_configuration(
                    &prefix, &bundle, &provided, None,
                ) {
                    Err(error) if error.code == "not_found" => {
                        let Some(root) =
                            installed_root.filter(|root| root.join("global.sqlite3").is_file())
                        else {
                            return Err(error);
                        };
                        let installed = GlobalStore::read_configuration(root)?;
                        devdesk_core::validate_domain_configuration(
                            &prefix,
                            &bundle,
                            &provided,
                            Some(&installed.state),
                        )?
                    }
                    result => result?,
                };
                (bundle.entries, bundle.defaults, configuration)
            } else {
                (vec![], json!({}), Default::default())
            };
        for workflow in sources.iter().filter(|source| source.r#type == "workflow") {
            let document: WorkflowDefinition = workflow.decode()?;
            for contract in document.operation_evidence.values() {
                require(
                    contract.verifier.starts_with(&prefix)
                        && manifest
                            .runtime
                            .as_ref()
                            .and_then(|runtime| runtime.handlers.get(&contract.verifier))
                            .is_some_and(|handler| handler.core.is_none()),
                    "工作流证据验证器必须由同一领域包注册",
                )?;
            }
        }
        check_tools(&prefix, &manifest, &sources)?;
        for (owner, entity) in &entity_types {
            for (reference, binding) in &entity.workflows {
                let workflow = sources
                    .iter()
                    .find(|row| row.r#type == "workflow" && row.id == *reference)
                    .ok_or_else(|| invalid("领域对象引用了未声明的工作流"))?;
                require(
                    workflow.data["inputs"].get(&binding.input).is_some()
                        && binding
                            .owner_relations
                            .keys()
                            .all(|port| binding.outputs.contains_key(port))
                        && binding.outputs.iter().all(|(name, target)| {
                            entity_types.get(target).is_some_and(|target| {
                                let links = binding
                                    .owner_relations
                                    .get(name)
                                    .map(Vec::as_slice)
                                    .unwrap_or_default();
                                links.iter().collect::<BTreeSet<_>>().len() == links.len()
                                    && links.iter().all(|link| target.relations.contains_key(link))
                                    && target.relations.iter().all(|(key, rule)| {
                                        if links.contains(key) {
                                            &rule.target == owner
                                                && rule.min_items <= 1
                                                && rule.max_items >= 1
                                        } else {
                                            rule.min_items == 0
                                        }
                                    })
                            }) && workflow.data["outputs"].get(name).is_some_and(|source| {
                                source["step"]
                                    .as_str()
                                    .is_some_and(|step| !step.starts_with('$'))
                                    && source["pointer"].as_str().is_none_or(str::is_empty)
                            })
                        }),
                    "领域对象工作流绑定引用了无效的输入或产物",
                )?;
            }
        }
        let mut integration_templates: BTreeMap<String, devdesk_domain::IntegrationTemplate> =
            BTreeMap::new();
        if let Some(path) = &manifest.integration_templates {
            integration_templates = decode_contract(
                &INTEGRATION_TEMPLATES_SCHEMA,
                files
                    .get(path)
                    .ok_or_else(|| invalid("领域集成模板文件缺失"))?,
            )?;
            for (template_id, template) in &integration_templates {
                require(
                    template_id.starts_with(&prefix),
                    "领域集成模板需要使用本包命名空间",
                )?;
                template.validate()?;
                for op in template.operations.values() {
                    jsonschema::options()
                        .offline()
                        .build(&op.input_schema)
                        .map_err(|_| invalid("集成模板输入 Schema 不可用"))?;
                    if let Some(output_schema) = &op.output_schema {
                        jsonschema::options()
                            .offline()
                            .build(output_schema)
                            .map_err(|_| invalid("集成模板输出 Schema 不可用"))?;
                    }
                }
            }
        }
        let capabilities = devdesk_core::domain_protocol::Capabilities::current();
        capabilities.negotiate(&manifest.requires)?;
        gate_extensions(&manifest, &sources)?;
        let automation_sources = automation_sources(&sources, &entity_types, &defaults)?;
        Ok(Self {
            digest: digest(bytes),
            manifest,
            files,
            contributions,
            sources: sources.into(),
            automation_sources: Arc::new(automation_sources),
            role_agent_bindings: configuration.role_agent_bindings,
            agent_workflows: configuration.agent_workflows,
            defaults,
            entity_types,
            integration_templates,
            verified_signature,
        })
    }

    fn signature_report(
        &self,
        trusted_keys: &[signature::TrustedKey],
    ) -> signature::SignatureReport {
        let mut report = self.verified_signature.clone();
        if report.status == "self_signed"
            && let Some(pk) = report.public_key.as_deref()
            && let Some(trusted) = trusted_keys
                .iter()
                .find(|k| k.public_key.trim() == pk.trim())
        {
            report.status = "trusted".into();
            report.key_id = Some(trusted.key_id.clone());
            report.publisher = Some(trusted.publisher.clone());
        }
        report
    }

    fn permission_review(&self, trusted_keys: &[signature::TrustedKey]) -> Value {
        let sig = self.signature_report(trusted_keys);
        let mut risk_flags = BTreeSet::<&'static str>::new();
        match sig.status.as_str() {
            "unsigned" => {
                risk_flags.insert("unsigned_package");
            }
            "self_signed" => {
                risk_flags.insert("untrusted_signer");
            }
            _ => {}
        }
        if self
            .manifest
            .requires
            .extensions
            .iter()
            .any(|ext| devdesk_core::extension_is_privileged(ext))
        {
            risk_flags.insert("privileged_extension");
        }
        let mut templates = Vec::new();
        for (id, tpl) in &self.integration_templates {
            risk_flags.insert("external_network_integration");
            let ops: Vec<Value> = tpl
                .operations
                .iter()
                .map(|(name, op)| {
                    if op.effect != "read_only" {
                        risk_flags.insert("mutating_external_tool");
                    }
                    json!({
                        "name": name,
                        "effect": op.effect,
                        "has_reconcile": op.reconcile_operation.is_some(),
                    })
                })
                .collect();
            templates.push(json!({
                "id": id,
                "kind": tpl.kind,
                "default_base_url": tpl.default_base_url,
                "auth_slots": tpl.auth_slots,
                "operations": ops,
            }));
        }
        let entity_types: Vec<Value> = self
            .entity_types
            .iter()
            .map(|(type_ref, spec)| {
                json!({
                    "type_ref": type_ref,
                    "indexes": spec.indexes,
                    "artifact_fields": spec.artifact_fields,
                })
            })
            .collect();
        let hooks: Vec<String> = self
            .manifest
            .extensions
            .iter()
            .flat_map(|(ext, decl)| decl.handlers.keys().map(move |h| format!("{ext}:{h}")))
            .collect();
        let core_inputs: Vec<String> = self
            .manifest
            .runtime
            .as_ref()
            .map(|rt| {
                rt.handlers
                    .values()
                    .filter_map(|h| h.core.clone())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect()
            })
            .unwrap_or_default();
        let ui_targets: Vec<Value> = self
            .manifest
            .ui
            .as_ref()
            .map(|ui| {
                ui.targets
                    .iter()
                    .map(|t| json!({"renderer": t.renderer}))
                    .collect()
            })
            .unwrap_or_default();
        let body = json!({
            "package": {
                "id": self.manifest.id,
                "version": self.manifest.version,
                "digest": self.digest,
                "domain_protocol": self.manifest.domain_protocol,
            },
            "signature": sig,
            "required_extensions": self.manifest.requires.extensions,
            "required_platform_handlers": self.manifest.requires.handlers,
            "required_rpc": self.manifest.requires.rpc,
            "required_core_inputs": core_inputs,
            "declared_hooks": hooks,
            "integration_templates": templates,
            "entity_types": entity_types,
            "ui_targets": ui_targets,
            "risk_flags": risk_flags.into_iter().collect::<Vec<_>>(),
        });
        let review_digest = digest(body.to_string().as_bytes());
        let mut out = body;
        out["review_digest"] = json!(review_digest);
        out
    }

    fn summary(&self) -> Value {
        json!({"digest":self.digest,"id":self.manifest.id,"version":self.manifest.version})
    }

    fn runtime(&self) -> Option<&Runtime> {
        self.manifest.runtime.as_ref()
    }

    /// The handler bound to `hook` of the extension `group`; `None` when none is bound.
    fn hook(&self, group: &str, hook: &str) -> Option<(&String, &Handler)> {
        let name = self.manifest.extensions.get(group)?.handlers.get(hook)?;
        self.runtime()?.handlers.get_key_value(name)
    }

    fn resource(&self, group: &str, collection: &str, key: &str) -> Option<&str> {
        self.manifest
            .extensions
            .get(group)?
            .resources
            .get(collection)?
            .get(key)
            .map(String::as_str)
    }
}

/// A tool of the package names one of its own handlers under its own namespace; a platform
/// tool it publishes names a handler this kernel has.
fn check_tools(prefix: &str, manifest: &Manifest, sources: &[ConfigurationRecord]) -> Result<()> {
    for source in sources.iter().filter(|source| source.r#type == "tool") {
        let Some(implementation) = source.data["implementation"].as_str() else {
            continue;
        };
        if implementation == "domain" {
            let tool: devdesk_domain::ToolDefinition = source.decode()?;
            require(
                tool.qualified_name.starts_with(prefix)
                    && tool.handler.as_deref().is_some_and(|handler| {
                        manifest
                            .runtime
                            .as_ref()
                            .is_some_and(|runtime| runtime.handlers.contains_key(handler))
                    }),
                "领域工具需要本包命名空间下的名称和本包注册的处理器",
            )?;
        } else if implementation == "platform" {
            let name = source.data["qualified_name"].as_str().unwrap_or_default();
            if !devdesk_core::handler_known(name) {
                return Err(err(
                    "handler_unsupported",
                    format!("领域包发布了本 Host 没有的平台处理器 {name} 上的工具"),
                ));
            }
        }
    }
    Ok(())
}

/// The extension-provided tools a package may use: those of the extension groups it requires.
fn extension_tools(required: &[String]) -> Result<Vec<ConfigurationRecord>> {
    Ok(devdesk_core::registered_extension_bundles()
        .into_iter()
        .flat_map(|bundle| bundle.entries)
        .filter(|source| {
            devdesk_core::extensions::group_of_handler(
                source.data["qualified_name"].as_str().unwrap_or_default(),
            )
            .is_some_and(|group| required.contains(&group.reference()))
        })
        .collect())
}

/// The kernel's sources a package's configuration may reference: everything the kernel
/// publishes, and the extension tools of the groups the package requires.
fn provided_sources(manifest: &Manifest) -> Result<Vec<ConfigurationRecord>> {
    crate::factory_bundle::initialize()?;
    let mut provided = devdesk_core::builtin_sources()?;
    provided.extend(extension_tools(&manifest.requires.extensions)?);
    Ok(provided)
}

/// A package may use an extension tool only through the group it belongs to. Naming the
/// group it did not require says more than the unresolved reference the check would find.
fn check_extension_references(sources: &[ConfigurationRecord], required: &[String]) -> Result<()> {
    let tools: Vec<ConfigurationRecord> = devdesk_core::registered_extension_bundles()
        .into_iter()
        .flat_map(|bundle| bundle.entries)
        .collect();
    for source in sources {
        for edge in configuration_edges(source)? {
            let Some(tool) = tools.iter().find(|tool| tool.id == edge.to) else {
                continue;
            };
            let handler = tool.data["qualified_name"].as_str().unwrap_or_default();
            if let Some(group) = devdesk_core::extensions::group_of_handler(handler)
                && !required.contains(&group.reference())
            {
                return Err(err(
                    "extension_unavailable",
                    format!(
                        "领域源 {} 引用的 {} 由扩展组 {} 提供，领域包没有声明依赖",
                        source.definition_id,
                        edge.to,
                        group.reference()
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// A package reaches an extension group only by requiring it, whether through a hook it
/// binds, a kernel input it declares or a platform tool it publishes or names as a producer.
fn gate_extensions(manifest: &Manifest, sources: &[ConfigurationRecord]) -> Result<()> {
    let declared = manifest
        .extensions
        .keys()
        .any(|reference| !manifest.requires.extensions.contains(reference));
    if declared {
        return Err(err(
            "extension_unavailable",
            "领域包在扩展组下绑定了钩子或资源，但没有在 requires.extensions 中声明依赖",
        ));
    }
    let group = |provided: Option<devdesk_core::ExtensionDescriptor>, what: &str| match provided {
        None => Ok(()),
        Some(group) => (manifest.requires.extensions.contains(&group.reference()))
            .then_some(())
            .ok_or_else(|| {
                err(
                    "extension_unavailable",
                    format!(
                        "{what}由扩展组 {} 提供，领域包没有声明依赖",
                        group.reference()
                    ),
                )
            }),
    };
    if let Some(runtime) = &manifest.runtime {
        for handler in runtime.handlers.values() {
            if let Some(core) = &handler.core {
                group(
                    devdesk_core::extensions::group_of_core_input(core.as_str()),
                    "这个内核输入 ",
                )?;
            }
        }
    }
    for source in sources {
        match source.r#type.as_str() {
            "tool" if source.data["implementation"] == "platform" => {
                let name = source.data["qualified_name"].as_str().unwrap_or_default();
                group(
                    devdesk_core::extensions::group_of_handler(name),
                    &format!("平台工具 {name} "),
                )?;
            }
            "delivery_type" => {
                for name in source.data["producer"]["tools"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    group(
                        devdesk_core::extensions::group_of_handler(name),
                        &format!("交付的来源工具 {name} "),
                    )?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

// Entity workflows own their private closure. Anything also reached by an
// ordinary source or a package default stays in the editable directory.
fn automation_sources(
    sources: &[ConfigurationRecord],
    entity_types: &BTreeMap<String, EntityType>,
    defaults: &Value,
) -> Result<BTreeSet<Id>> {
    if entity_types
        .values()
        .all(|entity| entity.workflows.is_empty())
    {
        return Ok(BTreeSet::new());
    }
    let edges: BTreeMap<_, _> = sources
        .iter()
        .map(|source| configuration_edges(source).map(|edges| (source.id.as_str(), edges)))
        .collect::<Result<_>>()?;
    let descendants = |mut pending: Vec<Id>| {
        let mut visited = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if let Some(children) = edges.get(id.as_str())
                && visited.insert(id)
            {
                pending.extend(children.iter().map(|edge| edge.to.clone()));
            }
        }
        visited
    };
    let private = descendants(
        entity_types
            .values()
            .flat_map(|entity| entity.workflows.keys().cloned())
            .collect(),
    );
    let mut visible: Vec<_> = edges
        .keys()
        .copied()
        .filter(|id| !private.contains(*id))
        .map(str::to_owned)
        .collect();
    visible.extend(
        defaults
            .as_object()
            .into_iter()
            .flat_map(|values| values.values().filter_map(Value::as_str))
            .map(str::to_owned),
    );
    let visible = descendants(visible);
    Ok(private
        .into_iter()
        .filter(|id| !visible.contains(id))
        .collect())
}

pub struct DomainConfigurationSources {
    pub namespace: String,
    pub records: Arc<[ConfigurationRecord]>,
    pub automation: Arc<BTreeSet<Id>>,
    pub defaults: Value,
}

#[derive(Clone)]
struct EnabledDomain {
    epoch: u64,
    package: Arc<Package>,
}

struct DomainSlot {
    state: RwLock<Option<EnabledDomain>>,
}

impl DomainSlot {
    fn new(enabled: Option<EnabledDomain>) -> Self {
        Self {
            state: RwLock::new(enabled),
        }
    }
}

struct ClockState {
    epoch: u64,
    primary_domain: Option<String>,
}

pub struct ProjectVisibility {
    pub active_digest: Option<Id>,
    pub(super) projects: BTreeSet<Id>,
    pub(super) unidentified_projects: BTreeSet<Id>,
}

impl ProjectVisibility {
    pub fn includes(&self, project: &str) -> bool {
        self.projects.contains(project) == self.active_digest.is_some()
    }

    pub fn retain_open_domain_projects(&mut self, mut is_open: impl FnMut(&str) -> bool) {
        if self.active_digest.is_some() {
            self.projects.retain(|id| is_open(id));
        }
    }
}

/// Manages multiple concurrently enabled domain packages with per-domain read/write
/// isolation. Lifecycle transitions on one domain only lock that domain's slot and
/// never block invocations or invalidate epochs of other concurrently enabled domains.
///
/// Lock ordering (strict, deadlock-free):
/// `slots` (short lookup only) -> `slot.state` -> `clock` -> `db`.
pub struct DomainPackages {
    pub(crate) root: PathBuf,
    data_parent: PathBuf,
    pub(crate) db: Mutex<Connection>,
    clock: RwLock<ClockState>,
    slots: RwLock<BTreeMap<String, Arc<DomainSlot>>>,
}

impl DomainPackages {
    pub fn registry_exists(root: &Path) -> bool {
        root.join("domain-packages.sqlite3").exists()
    }

    pub fn open(root: &Path, data_parent: &Path) -> Result<Self> {
        let path = root.join("domain-packages.sqlite3");
        reject_symlink(&path)?;
        let db = Connection::open(path).map_err(storage)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS domain_packages(
                digest TEXT PRIMARY KEY, id TEXT NOT NULL, version TEXT NOT NULL,
                zip BLOB NOT NULL, UNIQUE(id, version));
             CREATE TABLE IF NOT EXISTS domain_package_metadata(
                digest TEXT PRIMARY KEY REFERENCES domain_packages(digest) ON DELETE CASCADE,
                id TEXT NOT NULL,
                version TEXT NOT NULL,
                required_extensions TEXT NOT NULL,
                summary TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS domain_package_identities(
                digest TEXT PRIMARY KEY, id TEXT NOT NULL);
             INSERT OR IGNORE INTO domain_package_identities SELECT digest,id FROM domain_packages;
             CREATE TABLE IF NOT EXISTS domain_projects(
                project TEXT PRIMARY KEY, digest TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS domain_projects_digest ON domain_projects(digest);
             CREATE TABLE IF NOT EXISTS enabled_domains(
                domain_id TEXT PRIMARY KEY,
                digest TEXT NOT NULL REFERENCES domain_packages(digest),
                epoch INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS domain_epoch_clock(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                epoch INTEGER NOT NULL,
                primary_domain TEXT);
             CREATE TABLE IF NOT EXISTS domain_trusted_keys(
                key_id TEXT PRIMARY KEY,
                publisher TEXT NOT NULL,
                public_key TEXT NOT NULL,
                added_at INTEGER NOT NULL);
             INSERT OR IGNORE INTO domain_epoch_clock VALUES(1, 0, NULL);",
        )
        .map_err(storage)?;
        db.execute_batch(storage::SCHEMA).map_err(storage)?;
        storage::restore_package_identities(&db)?;
        db.execute_batch(crate::external_extensions::EXTERNAL_EXTENSION_SCHEMA)
            .map_err(storage)?;
        crate::external_extensions::registry::restore(&db, root, &Self::trusted_keys_locked(&db)?)?;
        // Backfill old metadata rows once so the package list reads only the index.
        let unindexed: Vec<String> = {
            let mut query = db
                .prepare(
                    "SELECT p.digest FROM domain_packages p
                     LEFT JOIN domain_package_metadata m ON m.digest=p.digest
                     WHERE json_type(m.summary,'$.runtime') IS NULL",
                )
                .map_err(storage)?;
            query
                .query_map([], |row| row.get(0))
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?
        };
        for installed_digest in unindexed {
            let archive: Vec<u8> = db
                .query_row(
                    "SELECT zip FROM domain_packages WHERE digest=?1",
                    [&installed_digest],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            if let Ok(package) = Package::read(&archive, Some(root))
                && package.digest == installed_digest
            {
                insert_package_metadata(&db, &package)?;
            }
        }
        let (mut clock_epoch, mut primary_domain): (u64, Option<String>) = db
            .query_row(
                "SELECT epoch, primary_domain FROM domain_epoch_clock WHERE singleton=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(storage)?;
        let rows: Vec<(String, String, u64, Vec<u8>)> = {
            let mut query = db
                .prepare(
                    "SELECT e.domain_id, e.digest, e.epoch, p.zip
                     FROM enabled_domains e
                     JOIN domain_packages p ON p.digest=e.digest
                     ORDER BY e.domain_id",
                )
                .map_err(storage)?;
            query
                .query_map([], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?
        };
        let mut slots = BTreeMap::new();
        let mut fallback_occurred = false;
        for (domain_id, installed_digest, domain_epoch, archive) in rows {
            clock_epoch = clock_epoch.max(domain_epoch);
            match storage::require_configured_storage(&db, &domain_id) {
                Ok(()) => {
                    if digest(&archive) == installed_digest
                        && crate::external_extensions::registry::package_dependency_unavailable(
                            &db,
                            &installed_digest,
                        )?
                    {
                        fallback_occurred = true;
                        clock_epoch = next_epoch(clock_epoch)?;
                        eprintln!(
                            "{}",
                            json!({"type":"domain_startup_fallback","domain":domain_id,
                            "epoch":clock_epoch,"reason":"extension_unavailable"})
                        );
                        continue;
                    }
                    let package = Arc::new(Package::read(&archive, Some(root))?);
                    if package.digest != installed_digest || package.manifest.id != domain_id {
                        return Err(err("storage", "活动领域包摘要与存储内容不符"));
                    }
                    if let Err(error) =
                        storage::recover_configured_projects(&db, root, data_parent, &domain_id)
                    {
                        eprintln!(
                            "{}",
                            json!({"type":"domain_project_recovery_failed","domain":domain_id,
                                "reason":error.code,"message":error.message})
                        );
                    }
                    slots.insert(
                        domain_id,
                        Arc::new(DomainSlot::new(Some(EnabledDomain {
                            epoch: domain_epoch,
                            package,
                        }))),
                    );
                }
                Err(error) if error.code == DOMAIN_STORAGE_UNAVAILABLE => {
                    fallback_occurred = true;
                    clock_epoch = next_epoch(clock_epoch)?;
                    db.execute(
                        "DELETE FROM enabled_domains WHERE domain_id=?",
                        [&domain_id],
                    )
                    .map_err(storage)?;
                    eprintln!(
                        "{}",
                        json!({"type":"domain_startup_fallback","domain":domain_id,
                            "epoch":clock_epoch,"reason":error.code,"message":error.message})
                    );
                }
                Err(error) => return Err(error),
            }
        }
        if primary_domain
            .as_deref()
            .is_none_or(|id| !slots.contains_key(id))
        {
            primary_domain = slots.keys().next().cloned();
            fallback_occurred = true;
        }
        if fallback_occurred {
            db.execute(
                "UPDATE domain_epoch_clock SET epoch=?1, primary_domain=?2 WHERE singleton=1",
                params![clock_epoch, primary_domain],
            )
            .map_err(storage)?;
        }
        Ok(Self {
            root: root.into(),
            data_parent: data_parent.into(),
            db: Mutex::new(db),
            clock: RwLock::new(ClockState {
                epoch: clock_epoch,
                primary_domain,
            }),
            slots: RwLock::new(slots),
        })
    }

    fn slot(&self, domain_id: &str) -> Arc<DomainSlot> {
        if let Some(slot) = self.slots.read().unwrap().get(domain_id) {
            return slot.clone();
        }
        self.slots
            .write()
            .unwrap()
            .entry(domain_id.to_owned())
            .or_insert_with(|| Arc::new(DomainSlot::new(None)))
            .clone()
    }

    fn slot_if_present(&self, domain_id: &str) -> Option<Arc<DomainSlot>> {
        self.slots.read().unwrap().get(domain_id).cloned()
    }

    fn snapshot_slots(&self) -> Vec<(String, Arc<DomainSlot>)> {
        self.slots
            .read()
            .unwrap()
            .iter()
            .map(|(id, slot)| (id.clone(), slot.clone()))
            .collect()
    }

    fn enabled_snapshot(&self) -> (u64, Option<String>, Vec<(String, EnabledDomain)>) {
        let slots = self.snapshot_slots();
        let mut enabled = Vec::new();
        for (id, slot) in slots {
            if let Some(entry) = slot.state.read().unwrap().clone() {
                enabled.push((id, entry));
            }
        }
        let clock = self.clock.read().unwrap();
        (clock.epoch, clock.primary_domain.clone(), enabled)
    }

    /// Resolves the target domain slot for a request, holding NO locks after returning the
    /// slot handle. Callers then acquire ONLY that single domain's `slot.state` read lock.
    fn resolve_slot(
        &self,
        domain_id: Option<&str>,
        expected_epoch: u64,
    ) -> Result<(Arc<DomainSlot>, u64)> {
        if let Some(id) = domain_id {
            let slot = self
                .slot_if_present(id)
                .ok_or_else(|| err("domain_inactive", "指定领域当前未启用"))?;
            let clock_epoch = self.clock.read().unwrap().epoch;
            return Ok((slot, clock_epoch));
        }
        let slots = self.snapshot_slots();
        let mut matched_by_epoch = None;
        for (id, slot) in &slots {
            if let Some(entry) = slot.state.read().unwrap().as_ref()
                && entry.epoch == expected_epoch
            {
                matched_by_epoch = Some((id.clone(), slot.clone()));
                break;
            }
        }
        let (clock_epoch, primary_domain) = {
            let clock = self.clock.read().unwrap();
            (clock.epoch, clock.primary_domain.clone())
        };
        if let Some((_, slot)) = matched_by_epoch {
            return Ok((slot, clock_epoch));
        }
        if expected_epoch != clock_epoch {
            return Err(err("domain_epoch_conflict", "活动的领域代次已变化"));
        }
        if let Some(primary) = primary_domain
            && let Some(slot) = self.slot_if_present(&primary)
        {
            return Ok((slot, clock_epoch));
        }
        for (_, slot) in slots {
            if slot.state.read().unwrap().is_some() {
                return Ok((slot, clock_epoch));
            }
        }
        Err(err("domain_inactive", "当前没有活动领域"))
    }

    fn verify_domain_epoch(expected: u64, domain_epoch: u64, clock_epoch: u64) -> Result<()> {
        if expected == domain_epoch || expected == clock_epoch {
            Ok(())
        } else {
            Err(err("domain_epoch_conflict", "活动的领域代次已变化"))
        }
    }

    pub fn epoch(&self) -> u64 {
        self.clock.read().unwrap().epoch
    }

    pub fn enabled_domain_epochs(&self) -> Vec<(String, u64)> {
        let (_, _, enabled) = self.enabled_snapshot();
        enabled
            .into_iter()
            .map(|(id, entry)| (id, entry.epoch))
            .collect()
    }

    pub fn status(&self) -> Value {
        self.status_for(None)
    }

    pub fn status_for(&self, domain_id: Option<&str>) -> Value {
        let (clock_epoch, primary_domain, enabled) = self.enabled_snapshot();
        let trusted = if std::env::var_os("DEVDESK_FORCE_DOMAIN_IFRAME").is_some_and(|v| v == "1") {
            Vec::new()
        } else if enabled.iter().any(|(_, entry)| {
            entry
                .package
                .manifest
                .ui
                .iter()
                .flat_map(|ui| &ui.targets)
                .any(|target| matches!(target.isolation, Some(UiIsolation::Inline)))
        }) {
            self.trusted_keys().unwrap_or_default()
        } else {
            Vec::new()
        };
        let targets_for = |package: &Package| {
            let targets = &package.manifest.ui.as_ref()?.targets;
            let allow_inline = !trusted.is_empty()
                && targets
                    .iter()
                    .any(|target| matches!(target.isolation, Some(UiIsolation::Inline)))
                && package.signature_report(&trusted).status == "trusted";
            Some(
                targets
                    .iter()
                    .map(|target| {
                        let mut value = json!(target);
                        value["isolation"] = json!(if allow_inline
                            && matches!(target.isolation, Some(UiIsolation::Inline))
                        {
                            "inline"
                        } else {
                            "iframe"
                        });
                        value
                    })
                    .collect::<Vec<_>>(),
            )
        };
        let domains: Vec<Value> = enabled
            .iter()
            .map(|(id, entry)| {
                let p = entry.package.as_ref();
                json!({
                    "id": id,
                    "digest": p.digest,
                    "version": p.manifest.version,
                    "epoch": entry.epoch,
                    "active": p.summary(),
                    "contributions": &p.contributions,
                    "targets": targets_for(p),
                    "sources": p.sources.as_ref(),
                    "agent_workflows": &p.agent_workflows,
                    "defaults": &p.defaults,
                    "project_connection": p.runtime().and_then(|r| r.project_connection.as_deref()),
                    "entity_types": &p.entity_types,
                    "integration_templates": &p.integration_templates,
                })
            })
            .collect();
        let selected = if let Some(requested) = domain_id {
            enabled.iter().find(|(id, _)| id == requested)
        } else {
            primary_domain
                .as_deref()
                .and_then(|id| enabled.iter().find(|(k, _)| k == id))
                .or_else(|| enabled.first())
        };
        let package = selected.map(|(_, entry)| entry.package.as_ref());
        json!({
            "epoch": clock_epoch,
            "domains": domains,
            "active": package.map(|p| p.summary()),
            "contributions": package.map(|p| &p.contributions),
            "targets": package.and_then(targets_for),
            "sources": package.map(|p| p.sources.as_ref()),
            "agent_workflows": package.map(|p| &p.agent_workflows),
            "defaults": package.map(|p| &p.defaults),
            "project_connection": package.and_then(|p| p.runtime()).and_then(|r| r.project_connection.as_deref()),
            "entity_types": package.map(|p| &p.entity_types),
            "integration_templates": package.map(|p| &p.integration_templates),
        })
    }

    pub fn sandbox_binding(
        &self,
        domain: &str,
        epoch: u64,
        digest: &str,
        contribution: &str,
    ) -> Result<SandboxBinding> {
        let unavailable = || err("permission_denied", "领域页面已停用或版本已变更");
        let slot = self.slot_if_present(domain).ok_or_else(unavailable)?;
        let guard = slot.state.read().unwrap();
        let entry = guard
            .as_ref()
            .filter(|entry| entry.epoch == epoch && entry.package.digest == digest)
            .ok_or_else(unavailable)?;
        let package = &entry.package;
        let (target, binding) = package
            .manifest
            .ui
            .iter()
            .flat_map(|ui| &ui.targets)
            .filter(|target| target.renderer == "web.react" && target.sdk == 1)
            .find_map(|target| {
                target
                    .bindings
                    .iter()
                    .find(|binding| binding.contribution == contribution)
                    .map(|binding| (target, binding))
            })
            .ok_or_else(|| err("not_found", "领域贡献未绑定页面"))?;
        require(
            binding.entry.starts_with("ui/web/"),
            "领域页面入口必须位于 ui/web/",
        )?;
        Ok(SandboxBinding {
            entry: binding.entry.clone(),
            export: binding.export.clone(),
            styles: target.styles.clone(),
            rpc: package.manifest.requires.rpc.clone(),
        })
    }

    pub fn sandbox_project_matches(&self, domain: &str, project: &str) -> Result<bool> {
        Ok(self.project_domain(project)?.as_deref() == Some(domain))
    }

    pub fn integration_template(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
        template_id: &str,
    ) -> Result<devdesk_domain::IntegrationTemplate> {
        let (slot, clock_epoch) = self.resolve_slot(domain_id, epoch)?;
        let guard = slot.state.read().unwrap();
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        entry
            .package
            .integration_templates
            .get(template_id)
            .cloned()
            .ok_or_else(|| err("not_found", "当前领域包未声明此集成模板"))
    }

    pub fn events_snapshot(&self) -> Value {
        let (clock_epoch, _, enabled) = self.enabled_snapshot();
        let domains: Vec<Value> = enabled
            .iter()
            .map(|(id, entry)| {
                json!({
                    "id": id,
                    "digest": entry.package.digest,
                    "version": entry.package.manifest.version,
                    "epoch": entry.epoch,
                })
            })
            .collect();
        json!({
            "epoch": clock_epoch,
            "domains": domains,
        })
    }

    pub fn installed(&self) -> Result<Value> {
        let db = self.db.lock().unwrap();
        let mut query = db
            .prepare(
                "SELECT p.digest,p.id,p.version,json_extract(m.summary,'$.runtime')
                 FROM domain_packages p LEFT JOIN domain_package_metadata m ON m.digest=p.digest
                 ORDER BY p.id,p.version",
            )
            .map_err(storage)?;
        let rows = query
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        Ok(json!(
            rows.into_iter()
                .map(|(digest, id, version, runtime)| {
                    let mut item = json!({"digest":digest,"id":id,"version":version});
                    if let Some(runtime) = runtime {
                        item["runtime"] = json!(runtime);
                    }
                    item
                })
                .collect::<Vec<_>>()
        ))
    }

    pub(crate) fn trusted_keys_locked(db: &Connection) -> Result<Vec<signature::TrustedKey>> {
        let mut query = db
            .prepare(
                "SELECT key_id, publisher, public_key, added_at
                 FROM domain_trusted_keys ORDER BY key_id",
            )
            .map_err(storage)?;
        query
            .query_map([], |row| {
                Ok(signature::TrustedKey {
                    key_id: row.get(0)?,
                    publisher: row.get(1)?,
                    public_key: row.get(2)?,
                    added_at: row.get(3)?,
                })
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)
    }

    pub fn add_trusted_key(
        &self,
        key_id: &str,
        publisher: &str,
        public_key: &str,
    ) -> Result<Value> {
        require(
            !key_id.trim().is_empty() && key_id.len() <= 128 && is_identifier(key_id),
            "信任公钥 key_id 需要合法标识",
        )?;
        require(
            !publisher.trim().is_empty() && publisher.len() <= 160,
            "发布者名称不能为空且不超过 160 字符",
        )?;
        signature::decode_public_key(public_key)?;
        let added_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let db = self.db.lock().unwrap();
        db.execute(
            "INSERT INTO domain_trusted_keys(key_id, publisher, public_key, added_at)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(key_id) DO UPDATE SET
                publisher=excluded.publisher,
                public_key=excluded.public_key,
                added_at=excluded.added_at",
            params![key_id, publisher.trim(), public_key.trim(), added_at],
        )
        .map_err(storage)?;
        crate::external_extensions::registry::revalidate_trust(
            &db,
            &self.root,
            &Self::trusted_keys_locked(&db)?,
        )?;
        Ok(json!({
            "key_id": key_id,
            "publisher": publisher.trim(),
            "public_key": public_key.trim(),
            "added_at": added_at,
        }))
    }

    pub fn list_trusted_keys(&self) -> Result<Value> {
        let db = self.db.lock().unwrap();
        let keys = Self::trusted_keys_locked(&db)?;
        Ok(json!({ "keys": keys }))
    }

    pub fn trusted_keys(&self) -> Result<Vec<signature::TrustedKey>> {
        let db = self.db.lock().unwrap();
        Self::trusted_keys_locked(&db)
    }

    pub fn remove_trusted_key(&self, key_id: &str) -> Result<Value> {
        let db = self.db.lock().unwrap();
        let removed = db
            .execute("DELETE FROM domain_trusted_keys WHERE key_id=?", [key_id])
            .map_err(storage)?;
        if removed > 0 {
            crate::external_extensions::registry::revalidate_trust(
                &db,
                &self.root,
                &Self::trusted_keys_locked(&db)?,
            )?;
        }
        Ok(json!({ "key_id": key_id, "removed": removed > 0 }))
    }

    /// Pre-install read-only signature & permission manifest review (does not mutate state).
    pub fn review(&self, bytes: &[u8]) -> Result<Value> {
        let package = Package::read(bytes, None)?;
        let db = self.db.lock().unwrap();
        let trusted = Self::trusted_keys_locked(&db)?;
        Ok(package.permission_review(&trusted))
    }

    pub fn install(&self, bytes: &[u8]) -> Result<Value> {
        let require_signed = std::env::var("DEVDESK_REQUIRE_SIGNED_DOMAINS")
            .ok()
            .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes"));
        self.install_with_options(bytes, None, require_signed)
    }

    pub fn install_with_options(
        &self,
        bytes: &[u8],
        approved_review_digest: Option<&str>,
        require_trusted_signature: bool,
    ) -> Result<Value> {
        let package = Package::read(bytes, None)?;
        let mut db = self.db.lock().unwrap();
        let trusted = Self::trusted_keys_locked(&db)?;
        let review = package.permission_review(&trusted);
        let sig_status = review["signature"]["status"].as_str().unwrap_or("unsigned");
        if require_trusted_signature {
            if sig_status == "unsigned" {
                return Err(err(
                    "domain_signature_required",
                    "当前策略要求领域包必须携带受信任的 Ed25519 签名",
                ));
            }
            if sig_status != "trusted" {
                return Err(err(
                    "domain_signature_untrusted",
                    "领域包签名公钥不在受信任发布者列表中",
                ));
            }
        }
        if let Some(expected_review) = approved_review_digest {
            let actual_review = review["review_digest"].as_str().unwrap_or("");
            if actual_review != expected_review {
                return Err(err(
                    "domain_review_mismatch",
                    "领域包权限审阅摘要与已确认摘要不符（包内容或信任状态已变化）",
                ));
            }
        }
        let tx = db.transaction().map_err(storage)?;
        tx.execute(
            "INSERT INTO domain_packages VALUES(?,?,?,?) ON CONFLICT(digest) DO NOTHING",
            params![
                package.digest,
                package.manifest.id,
                package.manifest.version,
                bytes
            ],
        )
        .map_err(|e| {
            if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                invalid("同一领域版本已登记了其他内容")
            } else {
                storage(e)
            }
        })?;
        insert_package_metadata(&tx, &package)?;
        // Project membership outlives the installed archive.
        tx.execute(
            "INSERT INTO domain_package_identities VALUES(?,?) ON CONFLICT(digest) DO UPDATE SET id=excluded.id",
            params![package.digest, package.manifest.id],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        let mut summary = package.summary();
        summary["signature"] = review["signature"].clone();
        summary["review_digest"] = review["review_digest"].clone();
        summary["review"] = review;
        Ok(summary)
    }

    pub fn activate(
        &self,
        digest: &str,
        expected: u64,
        prepare: impl FnOnce(Vec<String>) -> Result<()>,
        quiescent: impl FnOnce(Vec<String>) -> Result<()>,
    ) -> Result<u64> {
        let archive: Vec<u8> = self
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT zip FROM domain_packages WHERE digest=?",
                [digest],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage)?
            .ok_or_else(|| err("not_found", "领域包尚未安装"))?;
        let package = Arc::new(Package::read(&archive, Some(&self.root))?);
        if package.digest != digest {
            return Err(err("storage", "领域包内容与登记摘要不符"));
        }
        let domain_id = package.manifest.id.clone();
        let slot = self.slot(&domain_id);
        // Fast epoch pre-check before spawning Docker worker or reopening projects.
        {
            let current_slot_epoch = slot.state.read().unwrap().as_ref().map(|e| e.epoch);
            let clock_epoch = self.clock.read().unwrap().epoch;
            if let Some(slot_epoch) = current_slot_epoch {
                Self::verify_domain_epoch(expected, slot_epoch, clock_epoch)?;
            } else {
                check_epoch(expected, clock_epoch)?;
            }
        }
        if let Some(runtime) = package.runtime() {
            worker::describe(&package, runtime)?;
        }
        // Reopening a project can read the current domain lease.
        storage::recover_configured_projects(
            &self.db.lock().unwrap(),
            &self.root,
            &self.data_parent,
            &domain_id,
        )?;
        prepare(self.projects(&domain_id)?)?;
        // Only lock this domain's slot: other enabled domains keep executing concurrently.
        let mut slot_guard = slot.state.write().unwrap();
        let clock_epoch = self.clock.read().unwrap().epoch;
        if let Some(existing) = slot_guard.as_ref() {
            Self::verify_domain_epoch(expected, existing.epoch, clock_epoch)?;
            if existing.package.digest == digest {
                return Ok(existing.epoch);
            }
            if !package.retains_active_contract(&existing.package) {
                quiescent(self.projects(&existing.package.manifest.id)?)?;
            }
        } else {
            check_epoch(expected, clock_epoch)?;
        }
        let mut clock_guard = self.clock.write().unwrap();
        let epoch = next_epoch(clock_guard.epoch)?;
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction().map_err(storage)?;
        tx.execute(
            "INSERT INTO enabled_domains(domain_id, digest, epoch) VALUES(?1, ?2, ?3)
             ON CONFLICT(domain_id) DO UPDATE SET digest=excluded.digest, epoch=excluded.epoch",
            params![&domain_id, digest, epoch],
        )
        .map_err(storage)?;
        tx.execute(
            "UPDATE domain_epoch_clock SET epoch=?1, primary_domain=?2 WHERE singleton=1",
            params![epoch, &domain_id],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        let previous_digest = slot_guard
            .as_ref()
            .map(|existing| existing.package.digest.clone());
        *slot_guard = Some(EnabledDomain { epoch, package });
        *clock_guard = ClockState {
            epoch,
            primary_domain: Some(domain_id),
        };
        drop(db);
        drop(clock_guard);
        drop(slot_guard);
        if let Some(prev) = previous_digest
            && prev != digest
        {
            worker::evict_package(&prev);
        }
        Ok(epoch)
    }

    /// Installs and activates a packaged domain archive without launching Docker, for
    /// unit tests exercising Host catalog/project scoping against a real package.
    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn activate_for_test(&self, archive: &[u8]) -> Result<(String, u64)> {
        let installed = self.install(archive)?;
        let digest = installed["digest"]
            .as_str()
            .ok_or_else(|| err("storage", "领域包安装缺少摘要"))?
            .to_owned();
        let package = Arc::new(Package::read(archive, Some(&self.root))?);
        let domain_id = package.manifest.id.clone();
        let slot = self.slot(&domain_id);
        let mut slot_guard = slot.state.write().unwrap();
        if let Some(existing) = slot_guard.as_ref()
            && existing.package.digest == digest
        {
            return Ok((digest, existing.epoch));
        }
        let mut clock_guard = self.clock.write().unwrap();
        let epoch = next_epoch(clock_guard.epoch)?;
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction().map_err(storage)?;
        tx.execute(
            "INSERT INTO enabled_domains(domain_id, digest, epoch) VALUES(?1, ?2, ?3)
             ON CONFLICT(domain_id) DO UPDATE SET digest=excluded.digest, epoch=excluded.epoch",
            params![&domain_id, &digest, epoch],
        )
        .map_err(storage)?;
        tx.execute(
            "UPDATE domain_epoch_clock SET epoch=?1, primary_domain=?2 WHERE singleton=1",
            params![epoch, &domain_id],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        *slot_guard = Some(EnabledDomain { epoch, package });
        *clock_guard = ClockState {
            epoch,
            primary_domain: Some(domain_id),
        };
        Ok((digest, epoch))
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn active_digest_for_test(&self) -> Option<String> {
        let (_, primary, enabled) = self.enabled_snapshot();
        primary
            .as_deref()
            .and_then(|id| enabled.iter().find(|(k, _)| k == id))
            .or_else(|| enabled.first())
            .map(|(_, entry)| entry.package.digest.clone())
    }

    pub fn deactivate(
        &self,
        digest: &str,
        expected: u64,
        uninstall: bool,
        quiescent: impl FnOnce(Vec<String>) -> Result<()>,
    ) -> Result<u64> {
        // Identify which domain owns `digest` without taking any other domain's write lock.
        let target_domain: Option<String> = {
            let mut found = None;
            for (id, slot) in self.snapshot_slots() {
                if slot
                    .state
                    .read()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|entry| entry.package.digest == digest)
                {
                    found = Some(id);
                    break;
                }
            }
            if found.is_none() {
                found = self
                    .db
                    .lock()
                    .unwrap()
                    .query_row(
                        "SELECT id FROM domain_packages WHERE digest=?",
                        [digest],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(storage)?;
            }
            found
        };
        let Some(domain_id) = target_domain else {
            let clock_epoch = self.clock.read().unwrap().epoch;
            check_epoch(expected, clock_epoch)?;
            return Ok(clock_epoch);
        };
        let slot = self.slot(&domain_id);
        let mut slot_guard = slot.state.write().unwrap();
        let clock_epoch = self.clock.read().unwrap().epoch;
        let stopping = slot_guard
            .as_ref()
            .filter(|entry| entry.package.digest == digest);
        if let Some(entry) = stopping {
            Self::verify_domain_epoch(expected, entry.epoch, clock_epoch)?;
            quiescent(self.projects(&entry.package.manifest.id)?)?;
        } else if let Some(entry) = slot_guard.as_ref() {
            Self::verify_domain_epoch(expected, entry.epoch, clock_epoch)?;
        } else {
            check_epoch(expected, clock_epoch)?;
        }
        let was_stopping = stopping.is_some();
        let mut clock_guard = self.clock.write().unwrap();
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction().map_err(storage)?;
        let mut new_epoch = clock_guard.epoch;
        let mut next_primary = clock_guard.primary_domain.clone();
        if was_stopping {
            new_epoch = next_epoch(clock_guard.epoch)?;
            tx.execute(
                "DELETE FROM enabled_domains WHERE domain_id=?",
                [&domain_id],
            )
            .map_err(storage)?;
            if next_primary.as_deref() == Some(domain_id.as_str()) {
                next_primary = tx
                    .query_row(
                        "SELECT domain_id FROM enabled_domains ORDER BY epoch DESC LIMIT 1",
                        [],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(storage)?;
            }
            tx.execute(
                "UPDATE domain_epoch_clock SET epoch=?1, primary_domain=?2 WHERE singleton=1",
                params![new_epoch, &next_primary],
            )
            .map_err(storage)?;
        }
        if uninstall {
            tx.execute("DELETE FROM domain_packages WHERE digest=?", [digest])
                .map_err(storage)?;
        }
        tx.commit().map_err(storage)?;
        if was_stopping {
            *slot_guard = None;
            *clock_guard = ClockState {
                epoch: new_epoch,
                primary_domain: next_primary,
            };
        }
        drop(db);
        drop(clock_guard);
        drop(slot_guard);
        if was_stopping || uninstall {
            worker::evict_package(digest);
        }
        Ok(new_epoch)
    }

    pub fn check_epoch(&self, epoch: u64) -> Result<()> {
        self.check_epoch_for(None, epoch)
    }

    /// Validates `(domain_id, expected_epoch)` and returns the unique per-domain `slot.epoch`
    /// (or the global clock epoch when no domain is enabled and `domain_id` is `None`).
    pub fn pin_domain_epoch(&self, domain_id: Option<&str>, expected_epoch: u64) -> Result<u64> {
        match self.resolve_slot(domain_id, expected_epoch) {
            Ok((slot, clock_epoch)) => {
                let guard = slot.state.read().unwrap();
                let entry = guard
                    .as_ref()
                    .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
                Self::verify_domain_epoch(expected_epoch, entry.epoch, clock_epoch)?;
                Ok(entry.epoch)
            }
            Err(error) if error.code == "domain_inactive" && domain_id.is_none() => {
                let clock_epoch = self.clock.read().unwrap().epoch;
                check_epoch(expected_epoch, clock_epoch)?;
                Ok(clock_epoch)
            }
            Err(error) => Err(error),
        }
    }

    pub fn check_epoch_for(&self, domain_id: Option<&str>, epoch: u64) -> Result<()> {
        if let Some(id) = domain_id {
            let slot = self
                .slot_if_present(id)
                .ok_or_else(|| err("domain_inactive", "指定领域当前未启用"))?;
            let guard = slot.state.read().unwrap();
            let entry = guard
                .as_ref()
                .ok_or_else(|| err("domain_inactive", "指定领域当前未启用"))?;
            let clock_epoch = self.clock.read().unwrap().epoch;
            return Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch);
        }
        let clock_epoch = self.clock.read().unwrap().epoch;
        if epoch == clock_epoch {
            return Ok(());
        }
        for (_, slot) in self.snapshot_slots() {
            if slot
                .state
                .read()
                .unwrap()
                .as_ref()
                .is_some_and(|entry| entry.epoch == epoch)
            {
                return Ok(());
            }
        }
        Err(err("domain_epoch_conflict", "活动的领域代次已变化"))
    }

    pub fn defaults_at(&self, domain_id: Option<&str>, epoch: u64) -> Result<Option<Value>> {
        match self.resolve_slot(domain_id, epoch) {
            Ok((slot, clock_epoch)) => {
                let guard = slot.state.read().unwrap();
                let Some(entry) = guard.as_ref() else {
                    return Ok(None);
                };
                Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
                Ok(Some(entry.package.defaults.clone()))
            }
            Err(error) if error.code == "domain_inactive" && domain_id.is_none() => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn contribution_projection(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
        id: &str,
    ) -> Result<String> {
        let (slot, clock_epoch) = self.resolve_slot(domain_id, epoch)?;
        let guard = slot.state.read().unwrap();
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        entry
            .package
            .contributions
            .iter()
            .find(|item| item.id == id && item.projection)
            .map(|item| item.query.clone())
            .ok_or_else(|| err("method_not_found", "领域查询贡献未注册"))
    }

    /// Runs a handler of the targeted enabled package. `store` is the project a handler
    /// with the `domain.entities` input reads; without one such a handler is refused.
    pub fn invoke(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
        name: &str,
        input: Value,
        store: Option<EntitySource<'_>>,
    ) -> Result<Value> {
        let inferred_domain = if domain_id.is_none() {
            if let Some(project) = store.and_then(|s| s.project_id()) {
                self.project_domain(&project)?.filter(|id| !id.is_empty())
            } else {
                None
            }
        } else {
            None
        };
        let (slot, clock_epoch) =
            self.resolve_slot(domain_id.or(inferred_domain.as_deref()), epoch)?;
        let guard = slot.state.read().unwrap();
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        Self::run_handler(&entry.package, name, input, store)
    }

    fn run_handler(
        package: &Package,
        name: &str,
        input: Value,
        store: Option<EntitySource<'_>>,
    ) -> Result<Value> {
        let runtime = package
            .runtime()
            .ok_or_else(|| err("method_not_found", "领域没有运行端"))?;
        let handler = runtime
            .handlers
            .get(name)
            .ok_or_else(|| err("method_not_found", "领域操作未注册"))?;
        Self::run(package, name, handler, input, store)
    }

    /// Inputs of extension groups are resolved from the handler's input; `domain.entities`
    /// is read from the store of the project the handler runs in.
    fn run(
        package: &Package,
        name: &str,
        handler: &Handler,
        input: Value,
        store: Option<EntitySource<'_>>,
    ) -> Result<Value> {
        validate_exchange(handler.input_schema.as_ref(), &input)?;
        let core = match handler.core.as_deref() {
            Some("domain.entities") => {
                let selection = handler
                    .entities
                    .as_ref()
                    .ok_or_else(|| invalid("领域对象输入声明缺失"))?;
                let Some((store, project)) = store
                    .and_then(|store| store.project_id().map(|project| (store.as_ref(), project)))
                else {
                    return Err(err(
                        "invalid_params",
                        "这个处理器读取项目中的领域对象，需要指定项目",
                    ));
                };
                json!(devdesk_core::handler_entities(store, &project, selection)?)
            }
            Some(input_name) => {
                let selection = if devdesk_core::core_input_requires_selection(input_name) {
                    Some(
                        handler
                            .core_selection
                            .as_ref()
                            .ok_or_else(|| invalid("扩展输入选择声明缺失"))?,
                    )
                } else {
                    None
                };
                devdesk_core::provide_core_input(input_name, &input, selection)?
            }
            None => Value::Null,
        };
        let runtime = package
            .runtime()
            .ok_or_else(|| invalid("领域运行入口缺失"))?;
        let result = worker::invoke(package, runtime, name, input, core)?;
        validate_exchange(handler.output_schema.as_ref(), &result)?;
        Ok(result)
    }

    pub fn read_for_project(
        &self,
        project: &str,
        name: &str,
        input: Value,
        store: EntitySource<'_>,
    ) -> Result<Value> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = slot.state.read().unwrap();
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        Self::run_handler(&entry.package, name, input, Some(store))
    }

    /// A page of the entities of `types` in `project`, which has to belong to an enabled
    /// package. The package decides which types exist; `list` reads the project.
    pub fn entities(
        &self,
        project: &str,
        epoch: u64,
        types: &[String],
        after: Option<&str>,
        limit: usize,
        list: impl FnOnce(&[String], Option<&str>, usize) -> Result<Value>,
    ) -> Result<Value> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = slot.state.read().unwrap();
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let clock_epoch = self.clock.read().unwrap().epoch;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let undeclared = types
            .iter()
            .filter(|kind| !entry.package.entity_types.contains_key(*kind))
            .cloned()
            .collect::<Vec<_>>();
        if !undeclared.is_empty() {
            return Err(err(
                "not_found",
                format!("活动包未声明领域对象类型 {}", undeclared.join("、")),
            ));
        }
        list(types, after, limit)
    }

    /// Whether the package of `project` binds a handler to `hook` of the extension `group`.
    pub fn has_hook(&self, project: &str, group: &str, hook: &str) -> Result<bool> {
        let Some(package) = self.bound_package(project)? else {
            return Ok(false);
        };
        Ok(package.hook(group, hook).is_some())
    }

    /// Extension tool definitions required by the package bound to `project` (zero ZIP reads).
    pub fn extension_sources_for_project(&self, project: &str) -> Result<Vec<ConfigurationRecord>> {
        let Some(domain) = self.project_domain(project)?.filter(|id| !id.is_empty()) else {
            return Ok(Vec::new());
        };
        let extensions = self.project_required_extensions(project, &domain)?;
        extension_tools(&extensions)
    }

    /// Extension tool definitions required by a specific enabled domain (or primary domain).
    pub fn extension_sources_for(
        &self,
        domain_id: Option<&str>,
    ) -> Result<Vec<ConfigurationRecord>> {
        let (_, primary, enabled) = self.enabled_snapshot();
        let target = domain_id.or(primary.as_deref());
        let required = target
            .and_then(|id| enabled.iter().find(|(k, _)| k == id))
            .map(|(_, entry)| entry.package.manifest.requires.extensions.clone())
            .unwrap_or_default();
        extension_tools(&required)
    }

    /// Whether the package of `project` declared that it requires the extension `group`.
    pub fn extension_enabled(&self, project: &str, group: &str) -> Result<bool> {
        Ok(self.bound_package(project)?.is_some_and(|package| {
            package
                .manifest
                .requires
                .extensions
                .iter()
                .any(|required| required == group)
        }))
    }

    /// Runs the handler bound to that hook; `None` when the package binds none.
    pub fn hook(
        &self,
        project: &str,
        group: &str,
        hook: &str,
        input: Value,
        store: EntitySource<'_>,
    ) -> Result<Option<Value>> {
        let Some(package) = self.bound_package(project)? else {
            return Ok(None);
        };
        let Some((name, handler)) = package.hook(group, hook) else {
            return Ok(None);
        };
        Some(Self::run(&package, name, handler, input, Some(store))).transpose()
    }

    /// A UTF-8 file of `collection` in that group with its digest; `None` when none is published.
    pub fn resource(
        &self,
        project: &str,
        group: &str,
        collection: &str,
        key: &str,
    ) -> Result<Option<(String, String)>> {
        let Some(package) = self.bound_package(project)? else {
            return Ok(None);
        };
        let Some(path) = package.resource(group, collection, key) else {
            return Ok(None);
        };
        let content = std::str::from_utf8(&package.files[path]).map_err(storage)?;
        Ok(Some((
            package.manifest.files[path].clone(),
            content.to_owned(),
        )))
    }

    /// The enabled package bound to `project`. Only reads that domain's slot so a switch on
    /// another domain never causes contention.
    fn bound_package(&self, project: &str) -> Result<Option<Arc<Package>>> {
        let Some(domain) = self.project_domain(project)? else {
            return Ok(None);
        };
        if domain.is_empty() {
            return Err(err("domain_inactive", "项目所属领域当前不可用"));
        }
        let Some(slot) = self.slot_if_present(&domain) else {
            return Err(err("domain_inactive", "项目所属领域当前不可用"));
        };
        let guard = slot
            .state
            .try_read()
            .map_err(|_| err("domain_busy", "领域正在切换，请重新读取"))?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        Ok(Some(entry.package.clone()))
    }

    pub fn with_workflow<T>(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
        (reference, mode, project): (&str, &str, Option<&str>),
        start: impl FnOnce(WorkflowPackage<'_>) -> Result<T>,
    ) -> Result<T> {
        let resolved_domain = if let Some(project) = project {
            let bound = self.require_project_domain(project)?;
            if let Some(explicit) = domain_id {
                require(explicit == bound, "项目不属于指定领域")?;
            }
            Some(bound)
        } else {
            domain_id.map(str::to_owned)
        };
        let (slot, clock_epoch) = self.resolve_slot(resolved_domain.as_deref(), epoch)?;
        let guard = slot.state.read().unwrap();
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let package = entry.package.as_ref();
        if !package
            .sources
            .iter()
            .any(|row| row.r#type == "workflow" && row.id == reference)
        {
            return Err(err(
                "workflow_revision_unavailable",
                format!(
                    "当前领域包 {} v{} 缺少 Workflow {reference}",
                    package.manifest.id, package.manifest.version
                ),
            )
            .with_context(
                "domain_workflow_lookup",
                json!({"domain_id":package.manifest.id,"domain_version":package.manifest.version,
                "requested_workflow_ref":reference}),
            ));
        }
        if mode == "agent" && !package.agent_workflows.contains(reference) {
            return Err(err(
                "configuration_required",
                "此 Workflow 未配置编排 Agent",
            ));
        }
        let entity_bindings = package
            .entity_types
            .iter()
            .filter_map(|(owner_type, definition)| {
                let binding = definition.workflows.get(reference)?;
                let outputs = binding
                    .outputs
                    .iter()
                    .map(|(port, target)| {
                        (
                            port.clone(),
                            DomainOutputBinding {
                                type_ref: target.clone(),
                                schema: package.entity_types[target].schema.clone(),
                                owner_relations: binding
                                    .owner_relations
                                    .get(port)
                                    .cloned()
                                    .unwrap_or_default(),
                                indexes: package.entity_types[target].indexes.clone(),
                            },
                        )
                    })
                    .collect();
                Some((
                    owner_type.clone(),
                    DomainWorkflowBinding {
                        digest: package.digest.clone(),
                        owner_type: owner_type.clone(),
                        input: binding.input.clone(),
                        outputs,
                    },
                ))
            })
            .collect();
        let sources = package.execution_sources()?;
        start(WorkflowPackage {
            digest: &package.digest,
            sources: &sources,
            role_agent_bindings: &package.role_agent_bindings,
            entity_bindings,
        })
    }

    pub fn with_sources<T>(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
        connection: Option<&Value>,
        action: impl FnOnce(&str, &str, &[ConfigurationRecord], &[String], Option<Value>) -> Result<T>,
    ) -> Result<T> {
        let (slot, clock_epoch) = self.resolve_slot(domain_id, epoch)?;
        let guard = slot.state.read().unwrap();
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let package = entry.package.as_ref();
        let plan = connection
            .map(|input| {
                let handler = package
                    .runtime()
                    .and_then(|runtime| runtime.project_connection.as_deref())
                    .ok_or_else(|| err("unsupported", "活动领域没有声明项目连接处理器"))?;
                Self::run_handler(package, handler, input.clone(), None)
            })
            .transpose()?;
        let sources = package.execution_sources()?;
        action(
            &package.manifest.id,
            &package.digest,
            &sources,
            &package.manifest.requires.extensions,
            plan,
        )
    }

    fn projects(&self, domain: &str) -> Result<Vec<String>> {
        let db = self.db.lock().unwrap();
        let mut query = db
            .prepare("SELECT d.project FROM domain_projects d
                      JOIN domain_package_identities p ON p.digest=d.digest WHERE p.id=? ORDER BY d.project")
            .map_err(storage)?;
        query
            .query_map([domain], |row| row.get(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<_>>()
            .map_err(storage)
    }

    /// A directory view follows the committed pointer, scoped to the target domain when
    /// `domain_epoch` is supplied (either matching a domain's own epoch, explicit `domain_id`,
    /// or the primary domain at the current clock epoch).
    pub fn project_visibility(
        &self,
        domain_id: Option<&str>,
        domain_epoch: Option<u64>,
    ) -> Result<ProjectVisibility> {
        let db = self.db.lock().unwrap();
        let (active_digest, domain) = if let Some(expected) = domain_epoch {
            let (clock_epoch, primary_domain): (u64, Option<String>) = db
                .query_row(
                    "SELECT epoch, primary_domain FROM domain_epoch_clock WHERE singleton=1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .map_err(storage)?;
            let resolved: Option<(String, String, u64)> = if let Some(requested) = domain_id {
                db.query_row(
                    "SELECT domain_id, digest, epoch FROM enabled_domains WHERE domain_id=?",
                    [requested],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(storage)?
            } else {
                let by_epoch: Option<(String, String, u64)> = db
                    .query_row(
                        "SELECT domain_id, digest, epoch FROM enabled_domains WHERE epoch=?",
                        [expected],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()
                    .map_err(storage)?;
                if by_epoch.is_some() {
                    by_epoch
                } else if expected == clock_epoch {
                    if let Some(primary) = &primary_domain {
                        db.query_row(
                            "SELECT domain_id, digest, epoch FROM enabled_domains WHERE domain_id=?",
                            [primary],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        )
                        .optional()
                        .map_err(storage)?
                    } else {
                        db.query_row(
                            "SELECT domain_id, digest, epoch FROM enabled_domains ORDER BY epoch DESC LIMIT 1",
                            [],
                            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                        )
                        .optional()
                        .map_err(storage)?
                    }
                } else {
                    return Err(err("domain_epoch_conflict", "活动的领域代次已变化"));
                }
            };
            let Some((domain_id, digest, domain_epoch)) = resolved else {
                return Err(err("domain_inactive", "当前没有活动领域"));
            };
            Self::verify_domain_epoch(expected, domain_epoch, clock_epoch)?;
            (Some(digest), Some(domain_id))
        } else {
            (None, None)
        };
        let mut query = db
            .prepare(
                "SELECT d.project,p.id FROM domain_projects d
                      LEFT JOIN domain_package_identities p ON p.digest=d.digest
                      WHERE ?1 IS NULL OR p.id=?1 OR p.id IS NULL",
            )
            .map_err(storage)?;
        let mut projects = BTreeSet::new();
        let mut unidentified_projects = BTreeSet::new();
        let rows = query
            .query_map([&domain], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .map_err(storage)?;
        for row in rows {
            let (project, owner) = row.map_err(storage)?;
            if domain.is_none() || owner.is_some() {
                projects.insert(project);
            } else {
                unidentified_projects.insert(project);
            }
        }
        Ok(ProjectVisibility {
            active_digest,
            projects,
            unidentified_projects,
        })
    }

    pub fn configuration_scope(
        &self,
        domain_id: Option<&str>,
        domain_epoch: Option<u64>,
    ) -> Result<(ProjectVisibility, Option<DomainConfigurationSources>)> {
        let Some(epoch) = domain_epoch else {
            return Ok((self.project_visibility(None, None)?, None));
        };
        let (slot, clock_epoch) = self.resolve_slot(domain_id, epoch)?;
        // A project RPC may already pin the domain. Never wait for a second
        // lease while a switch on this domain is waiting for the write lock.
        let guard = slot
            .state
            .try_read()
            .map_err(|_| err("domain_busy", "领域正在切换，请重新读取配置"))?;
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let visibility =
            self.project_visibility(Some(&entry.package.manifest.id), Some(entry.epoch))?;
        let package = entry.package.as_ref();
        let sources = DomainConfigurationSources {
            namespace: format!("{}.", package.manifest.id),
            records: package.execution_sources()?.into(),
            automation: package.automation_sources.clone(),
            defaults: package.defaults.clone(),
        };
        Ok((visibility, Some(sources)))
    }

    /// Ephemeral read-only configuration sources for the targeted domain at `epoch`, used to
    /// overlay global catalog commands in memory without writing copies into `global.sqlite3`.
    pub fn domain_sources_at(
        &self,
        domain_id: Option<&str>,
        epoch: u64,
    ) -> Result<Vec<ConfigurationRecord>> {
        match self.resolve_slot(domain_id, epoch) {
            Ok((slot, clock_epoch)) => {
                let guard = slot
                    .state
                    .try_read()
                    .map_err(|_| err("domain_busy", "领域正在切换，请重试"))?;
                let Some(entry) = guard.as_ref() else {
                    return Ok(Vec::new());
                };
                Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
                entry.package.execution_sources()
            }
            Err(error) if error.code == "domain_inactive" && domain_id.is_none() => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    /// The current global clock epoch when at least one domain is enabled.
    pub fn active_epoch(&self) -> Result<Option<u64>> {
        let (clock_epoch, _, enabled) = self.enabled_snapshot();
        Ok((!enabled.is_empty()).then_some(clock_epoch))
    }

    /// The ids of every package this dataset has held.
    pub fn package_ids(&self) -> Result<Vec<String>> {
        let db = self.db.lock().unwrap();
        let mut query = db
            .prepare("SELECT DISTINCT id FROM domain_package_identities")
            .map_err(storage)?;
        query
            .query_map([], |row| row.get(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<_>>()
            .map_err(storage)
    }

    /// Returns `true` if `project` is unbound or its bound domain is currently enabled.
    pub fn permits_project(&self, project: &str) -> Result<bool> {
        let Some(domain) = self.project_domain(project)? else {
            return Ok(true);
        };
        if domain.is_empty() {
            return Ok(false);
        }
        Ok(self
            .slot_if_present(&domain)
            .is_some_and(|slot| slot.state.read().unwrap().is_some()))
    }

    fn project_domain(&self, project: &str) -> Result<Option<String>> {
        self.db
            .lock()
            .unwrap()
            .query_row(
                "SELECT coalesce(p.id, '') FROM domain_projects d
                 LEFT JOIN domain_package_identities p ON p.digest=d.digest WHERE d.project=?",
                [project],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)
    }

    fn require_project_domain(&self, project: &str) -> Result<String> {
        let saved = self.project_domain(project)?;
        saved
            .filter(|id| !id.is_empty())
            .ok_or_else(|| err("blocked", "项目不属于任何领域"))
    }

    pub fn project_package_namespace(&self, project: &str) -> Result<Option<String>> {
        Ok(self
            .project_domain(project)?
            .filter(|id| !id.is_empty())
            .map(|id| format!("{id}.")))
    }

    fn project_required_extensions(&self, project: &str, domain: &str) -> Result<Vec<String>> {
        if let Some(slot) = self.slot_if_present(domain) {
            let guard = slot
                .state
                .try_read()
                .map_err(|_| err("domain_busy", "领域正在切换，请重试"))?;
            if let Some(entry) = guard.as_ref() {
                return Ok(entry.package.manifest.requires.extensions.clone());
            }
        }
        // Read directly from the SQL metadata index — never decompress ZIP archives on the hot path.
        let raw: Option<String> = self
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT m.required_extensions FROM domain_projects d
                 JOIN domain_package_metadata m ON m.digest=d.digest
                 WHERE d.project=?",
                [project],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        match raw {
            Some(json_text) => serde_json::from_str(&json_text).map_err(storage),
            None => Ok(Vec::new()),
        }
    }

    /// What a project may inherit from the global catalog: every known package id (to identify
    /// domain-owned copies), this project's own `{id}.` namespace, and the extension tool
    /// identities its package's extension groups provide.
    pub fn project_allowed_domain_sources(
        &self,
        project: &str,
    ) -> Result<(Vec<String>, Option<String>, BTreeSet<String>)> {
        let package_ids = self.package_ids()?;
        let Some(domain) = self.project_domain(project)?.filter(|id| !id.is_empty()) else {
            return Ok((package_ids, None, BTreeSet::new()));
        };
        let extensions = self.project_required_extensions(project, &domain)?;
        let tools = extension_tools(&extensions)?
            .into_iter()
            .map(|record| record.definition_id)
            .collect();
        Ok((package_ids, Some(format!("{domain}.")), tools))
    }

    pub fn bind_project(&self, project: &str, digest: &str) -> Result<()> {
        self.bind_project_at(project, digest, None)
    }

    pub fn bind_copied_project(&self, project: &str, digest: &str, root: &Path) -> Result<()> {
        self.bind_project_at(project, digest, Some(root))
    }

    fn bind_project_at(&self, project: &str, digest: &str, root: Option<&Path>) -> Result<()> {
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction().map_err(storage)?;
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO domain_projects VALUES(?,?)",
                params![project, digest],
            )
            .map_err(storage)?;
        let same_domain: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM domain_projects d
                 JOIN domain_package_identities p ON p.digest=d.digest
                 JOIN domain_packages active ON active.id=p.id
                 WHERE d.project=?1 AND active.digest=?2)",
                params![project, digest],
                |row| row.get(0),
            )
            .map_err(storage)?;
        require(same_domain, "项目已登记到其他领域")?;
        if inserted == 1 {
            let package: String = tx
                .query_row(
                    "SELECT id FROM domain_packages WHERE digest=?1",
                    [digest],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            let destination = storage::project_import_root(&tx, &self.data_parent, &package)?;
            tx.execute(
                "INSERT INTO domain_project_storage(project,data_root) VALUES(?1,?2)",
                params![project, destination.to_str()],
            )
            .map_err(storage)?;
        }
        if let Some(expected) = root {
            let pinned: Option<String> = tx
                .query_row(
                    "SELECT data_root FROM domain_project_storage WHERE project=?",
                    [project],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage)?;
            if pinned.as_deref().map(Path::new) != Some(expected) {
                return Err(err(
                    "revision_conflict",
                    "领域项目数据目录已改变，请重新打开项目",
                ));
            }
        }
        tx.commit().map_err(storage)
    }

    pub fn with_project<T>(
        &self,
        project: &str,
        epoch: u64,
        action: impl FnOnce(&str) -> Result<T>,
    ) -> Result<T> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = slot.state.read().unwrap();
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let clock_epoch = self.clock.read().unwrap().epoch;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        action(&entry.package.digest)
    }

    pub fn entity_type(
        &self,
        project: &str,
        type_ref: &str,
    ) -> Result<Option<devdesk_core::ports::DomainEntityTypeSpec>> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = slot.state.read().unwrap();
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        Ok(entry.package.entity_types.get(type_ref).map(|entity| {
            devdesk_core::ports::DomainEntityTypeSpec {
                package_digest: entry.package.digest.clone(),
                schema: entity.schema.clone(),
                relations: entity.relations.clone(),
                indexes: entity.indexes.clone(),
                artifact_fields: entity.artifact_fields.clone(),
            }
        }))
    }

    pub fn with_work_purge<T>(
        &self,
        project: &str,
        epoch: u64,
        (parent, child, relation): (&str, &str, &str),
        action: impl FnOnce(BTreeMap<String, BTreeSet<String>>) -> Result<T>,
    ) -> Result<T> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = slot.state.read().unwrap();
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let clock_epoch = self.clock.read().unwrap().epoch;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let package = entry.package.as_ref();
        require(
            parent != child
                && package.entity_types.contains_key(parent)
                && package
                    .entity_types
                    .get(child)
                    .and_then(|child| child.relations.get(relation))
                    .is_some_and(|link| {
                        link.target == parent && link.min_items == 1 && link.max_items == 1
                    }),
            "永久删除需要活动领域声明的具有唯一父归属的子对象关系",
        )?;
        let optional_relations = package
            .entity_types
            .iter()
            .filter_map(|(type_ref, entity)| {
                let links: BTreeSet<_> = entity
                    .relations
                    .iter()
                    .filter(|(_, link)| {
                        link.min_items == 0 && (link.target == parent || link.target == child)
                    })
                    .map(|(name, _)| name.clone())
                    .collect();
                (!links.is_empty()).then(|| (type_ref.clone(), links))
            })
            .collect();
        action(optional_relations)
    }

    pub fn validate_entity(
        &self,
        project: &str,
        epoch: u64,
        (reference, data): (&str, &Value),
        write: impl FnOnce(&str, &BTreeMap<String, DomainRelation>, Value, &[String]) -> Result<Value>,
    ) -> Result<Value> {
        let domain = self.require_project_domain(project)?;
        let slot = self
            .slot_if_present(&domain)
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let guard = slot.state.read().unwrap();
        let entry = guard
            .as_ref()
            .ok_or_else(|| err("domain_inactive", "项目所属领域当前不可用"))?;
        let clock_epoch = self.clock.read().unwrap().epoch;
        Self::verify_domain_epoch(epoch, entry.epoch, clock_epoch)?;
        let package = entry.package.as_ref();
        let entity = package
            .entity_types
            .get(reference)
            .ok_or_else(|| err("not_found", "活动包未声明此领域对象类型"))?;
        require(data.to_string().len() <= 16 * 1024, "领域对象数据超出预算")?;
        validate_exchange(Some(&entity.schema), data)?;
        let index = devdesk_core::index_entries(&entity.indexes, data)?;
        write(
            &package.digest,
            &entity.relations,
            index,
            &entity.artifact_fields,
        )
    }

    /// Pins existing public project endpoints to the project's bound enabled domain.
    pub fn with_public_project<T>(
        &self,
        project: &str,
        epoch: Option<u64>,
        action: impl FnOnce(Option<u64>) -> Result<T>,
    ) -> Result<T> {
        let Some(saved) = self.project_domain(project)? else {
            if epoch.is_some() {
                return Err(err("domain_inactive", "项目未绑定领域包"));
            }
            return action(None);
        };
        if saved.is_empty() {
            return Err(err("domain_inactive", "项目所属领域当前不可用"));
        }
        let Some(slot) = self.slot_if_present(&saved) else {
            return Err(err("domain_inactive", "项目所属领域当前不可用"));
        };
        let guard = slot.state.read().unwrap();
        let Some(entry) = guard.as_ref() else {
            return Err(err("domain_inactive", "项目所属领域当前不可用"));
        };
        let expected =
            epoch.ok_or_else(|| err("invalid_params", "领域项目请求需要 domain_epoch"))?;
        let clock_epoch = self.clock.read().unwrap().epoch;
        Self::verify_domain_epoch(expected, entry.epoch, clock_epoch)?;
        action(Some(entry.epoch))
    }

    pub fn asset(&self, domain_id: &str, epoch: u64, digest: &str, path: &str) -> Option<Vec<u8>> {
        if !path.starts_with("ui/web/")
            || !matches!(
                Path::new(path).extension().and_then(|e| e.to_str()),
                Some("js" | "mjs" | "css" | "png" | "jpg" | "webp")
            )
        {
            return None;
        }
        let slot = self.slot_if_present(domain_id)?;
        let guard = slot.state.read().unwrap();
        let entry = guard.as_ref()?;
        let clock_epoch = self.clock.read().unwrap().epoch;
        if (epoch != entry.epoch && epoch != clock_epoch) || entry.package.digest != digest {
            return None;
        }
        entry.package.files.get(path).cloned()
    }
}

fn insert_package_metadata(db: &Connection, package: &Package) -> Result<()> {
    let required_extensions =
        serde_json::to_string(&package.manifest.requires.extensions).map_err(storage)?;
    let runtime = package.runtime().map(|runtime| {
        if runtime.entry.ends_with(".wasm") {
            ".wasm"
        } else {
            ".mjs"
        }
    });
    let mut summary = package.summary();
    summary["runtime"] = json!(runtime);
    db.execute(
        "INSERT INTO domain_package_metadata(digest, id, version, required_extensions, summary)
         VALUES(?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(digest) DO UPDATE SET
            id=excluded.id,
            version=excluded.version,
            required_extensions=excluded.required_extensions,
            summary=excluded.summary",
        params![
            package.digest,
            package.manifest.id,
            package.manifest.version,
            required_extensions,
            summary.to_string(),
        ],
    )
    .map_err(storage)?;
    Ok(())
}

/// Whether a record of the global catalog is a copy of a domain's source: a tool one of
/// the kernel's engineering groups provides, or a definition in a package's namespace
/// (`<package id>.<name>`, also for a template member of such a definition). The
/// directory view shows such a copy only while the active domain provides the source.
pub fn is_domain_record(record: &ConfigurationRecord, packages: &[String]) -> bool {
    let identity = record.definition_id.as_str();
    devdesk_core::registered_extension_bundles()
        .iter()
        .any(|bundle| {
            bundle
                .entries
                .iter()
                .any(|entry| entry.definition_id == identity)
        })
        || packages.iter().any(|id| {
            identity
                .strip_prefix(id.as_str())
                .is_some_and(|rest| rest.starts_with('.'))
        })
}

fn check_epoch(expected: u64, actual: u64) -> Result<()> {
    if expected != actual {
        return Err(err("domain_epoch_conflict", "活动的领域代次已变化"));
    }
    Ok(())
}

fn next_epoch(epoch: u64) -> Result<u64> {
    epoch
        .checked_add(1)
        .ok_or_else(|| err("storage", "领域代次溢出"))
}

/// Parses a packaged domain archive into the catalog sources (required extension tools
/// followed by the package's own configurations) and its declared defaults for tests.
#[cfg(any(test, feature = "test-fixtures"))]
pub fn package_catalog_sources(archive: &[u8]) -> Result<(Vec<ConfigurationRecord>, Value)> {
    let package = Package::read(archive, None)?;
    let mut records = extension_tools(&package.manifest.requires.extensions)?;
    records.extend(package.sources.iter().cloned());
    Ok((records, package.defaults))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const ENTRY: &str = "runtime/worker.mjs";
    const GIT: &str = "engineering.git/1";
    const TESTS: &str = "engineering.tests/1";

    const SOFTWARE: &[u8] =
        include_bytes!("../../../tests/fixtures/domain-packages/software-development-current.zip");

    fn zip(files: BTreeMap<String, Vec<u8>>) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in files {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&body).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn archive(manifest: Value, extra: &[(&str, &[u8])]) -> Vec<u8> {
        devdesk_engineering::register();
        let mut files =
            BTreeMap::from([(ENTRY.to_owned(), b"export const handlers = {};".to_vec())]);
        for (name, body) in extra {
            files.insert((*name).to_owned(), body.to_vec());
        }
        let mut manifest = manifest;
        manifest["files"] = json!(
            files
                .iter()
                .map(|(name, body)| (name.clone(), digest(body)))
                .collect::<BTreeMap<_, _>>()
        );
        files.insert(
            "manifest.json".into(),
            serde_json::to_vec(&manifest).unwrap(),
        );
        zip(files)
    }

    /// The software package with `edit` applied to its manifest; file digests are untouched.
    /// Returns what the accepted package requires.
    fn software(edit: impl FnOnce(&mut Value)) -> Result<devdesk_core::domain_protocol::Requires> {
        devdesk_engineering::register();
        crate::factory_bundle::initialize()?;
        let mut original = zip::ZipArchive::new(Cursor::new(SOFTWARE)).unwrap();
        let mut files = BTreeMap::new();
        for index in 0..original.len() {
            let mut entry = original.by_index(index).unwrap();
            let mut body = Vec::new();
            entry.read_to_end(&mut body).unwrap();
            files.insert(entry.name().to_owned(), body);
        }
        let mut manifest: Value =
            serde_json::from_slice(&files.remove("manifest.json").unwrap()).unwrap();
        edit(&mut manifest);
        files.insert(
            "manifest.json".into(),
            serde_json::to_vec(&manifest).unwrap(),
        );
        Ok(Package::read(&zip(files), None)?.manifest.requires)
    }

    fn handler(core: Option<&str>) -> Value {
        let mut handler = json!({
            "input_schema": {"type": "object"},
            "output_schema": {"type": "object"},
        });
        if let Some(core) = core {
            handler["core"] = json!(core);
            handler["core_selection"] = json!({"files": [], "searches": {}});
        }
        handler
    }

    fn package(extensions: Value, handlers: Value) -> Vec<u8> {
        archive(
            json!({
                "format": 2, "id": "sample", "version": "1", "domain_protocol": 3,
                "requires": {"extensions": [GIT, TESTS]},
                "extensions": extensions,
                "runtime": {"entry": ENTRY, "handlers": handlers},
            }),
            &[("runtime/reporter.mjs", b"// reporter")],
        )
    }

    fn bound() -> Vec<u8> {
        package(
            json!({
                GIT: {"handlers": {"worktree_branch": "sample.branch"}},
                TESTS: {"handlers": {"test_discovery": "sample.discover"},
                        "resources": {"reporters": {"node_test": "runtime/reporter.mjs"}}},
            }),
            json!({"sample.branch": handler(None), "sample.discover": handler(Some("engineering.git.snapshot"))}),
        )
    }

    #[test]
    fn hooks_and_resources_resolve_through_the_declared_group() {
        let package = Package::read(&bound(), None).unwrap();
        assert_eq!(
            package
                .hook(GIT, "worktree_branch")
                .map(|(name, _)| name.as_str()),
            Some("sample.branch")
        );
        assert!(package.hook(GIT, "test_discovery").is_none());
        assert!(package.hook(TESTS, "worktree_branch").is_none());
        assert_eq!(
            package.resource(TESTS, "reporters", "node_test"),
            Some("runtime/reporter.mjs")
        );
        assert_eq!(
            package.resource(TESTS, "reporters", "python_unittest"),
            None
        );
    }

    #[test]
    fn a_hook_only_accepts_handlers_with_the_kernel_input_of_its_group() {
        let branches = json!({"sample.branch": handler(Some("engineering.git.head"))});
        let invalid = package(
            json!({GIT: {"handlers": {"worktree_branch": "sample.branch"}}}),
            branches,
        );
        assert!(Package::read(&invalid, None).is_err());
        let discovers = json!({"sample.discover": handler(None)});
        let invalid = package(
            json!({TESTS: {"handlers": {"test_discovery": "sample.discover"}}}),
            discovers,
        );
        assert!(Package::read(&invalid, None).is_err());
        let without_schemas = json!({"sample.branch": json!({"core": null})});
        let invalid = package(
            json!({GIT: {"handlers": {"worktree_branch": "sample.branch"}}}),
            without_schemas,
        );
        assert!(Package::read(&invalid, None).is_err());
    }

    #[test]
    fn groups_hooks_and_collections_must_be_declared_by_the_kernel() {
        let handlers = json!({"sample.branch": handler(None)});
        for extensions in [
            json!({"engineering.unknown/1": {"handlers": {"worktree_branch": "sample.branch"}}}),
            json!({GIT: {"handlers": {"rename_worktree": "sample.branch"}}}),
            json!({GIT: {"resources": {"reporters": {"node_test": "runtime/reporter.mjs"}}}}),
            json!({TESTS: {"resources": {"images": {"node_test": "runtime/reporter.mjs"}}}}),
            json!({TESTS: {"resources": {"reporters": {"node_test": "runtime/missing.mjs"}}}}),
        ] {
            assert!(Package::read(&package(extensions, handlers.clone()), None).is_err());
        }
    }

    #[test]
    fn the_software_package_declares_the_surface_it_uses() {
        devdesk_engineering::register();
        let requires = software(|_| {}).unwrap();
        assert!(requires.handlers.contains(&"tests.run".to_owned()));
        assert!(
            requires
                .extensions
                .contains(&"engineering.git/1".to_owned())
        );
        assert!(
            requires
                .extensions
                .contains(&"engineering.tests/1".to_owned())
        );
    }

    #[test]
    fn a_kernel_input_is_a_name_of_the_catalog() {
        let requires = software(|manifest| {
            manifest["runtime"]["handlers"]["software-development.tests.discover"]["core"] =
                json!("engineering.git.snapshot");
        })
        .unwrap();
        assert!(
            requires
                .extensions
                .contains(&"engineering.git/1".to_owned())
        );
        for (input, code) in [
            ("git_snapshot", "handler_unsupported"),
            ("engineering.git.merge", "handler_unsupported"),
        ] {
            let error = software(|manifest| {
                manifest["runtime"]["handlers"]["software-development.tests.discover"]["core"] =
                    json!(input);
            })
            .unwrap_err();
            assert_eq!(error.code, code, "{input}");
            assert!(error.message.contains(input), "{}", error.message);
        }
    }

    #[test]
    fn an_entity_input_names_types_the_package_declares() {
        let types =
            br#"{"sample.item:1":{"name":"Item","schema":{"type":"object"},"relations":{}}}"#;
        let listing = |handler: Value| {
            archive(
                json!({
                    "format": 2, "id": "sample", "version": "1", "domain_protocol": 3,
                    "requires": {}, "extensions": {},
                    "entity_types": "configurations/entity-types/sample.json",
                    "runtime": {"entry": ENTRY, "handlers": {"sample.list": handler}},
                }),
                &[("configurations/entity-types/sample.json", types)],
            )
        };
        let entity_handler = |entities: Option<Value>| {
            let mut handler = handler(None);
            handler["core"] = json!("domain.entities");
            if let Some(entities) = entities {
                handler["entities"] = entities;
            }
            handler
        };
        // The input belongs to the kernel: a package requires no extension group to use it.
        for selection in [
            json!({"types": ["sample.item:1"]}),
            json!({"types": ["sample.item:1"], "max_items": 200}),
        ] {
            let package = Package::read(&listing(entity_handler(Some(selection.clone()))), None);
            assert!(package.is_ok(), "{selection}: {:?}", package.err());
        }
        for selection in [
            json!({"types": ["sample.other:1"]}),
            json!({"types": ["item:1"]}),
            json!({"types": []}),
            json!({"types": ["sample.item:1", "sample.item:1"]}),
            json!({"types": ["sample.item:1"], "max_items": 0}),
            json!({"types": ["sample.item:1"], "max_items": 201}),
            json!({"types": ["sample.item:1"], "related": []}),
        ] {
            let error = Package::read(&listing(entity_handler(Some(selection.clone()))), None)
                .err()
                .expect("an entity input outside the package's types is refused");
            assert_eq!(error.code, "invalid_domain_package", "{selection}");
        }
        let error = Package::read(&listing(entity_handler(None)), None)
            .err()
            .expect("the entity input needs its selection");
        assert_eq!(error.code, "invalid_domain_package");
        let mut stray = handler(None);
        stray["entities"] = json!({"types": ["sample.item:1"]});
        let error = Package::read(&listing(stray), None)
            .err()
            .expect("a selection without its input is refused");
        assert_eq!(error.code, "invalid_domain_package");
    }

    #[test]
    fn a_handler_refusal_reaches_the_caller_with_its_code() {
        let worker = |error: Value| {
            worker::answer(
                json!({"jsonrpc":"2.0","id":"1","error":error}),
                "1",
                Some("shop.order.validate"),
            )
        };
        let refusal = worker(json!({"code":-32000,"message":"订单结构不合法",
            "data":{"code":"order_invalid","refused":true}}))
        .unwrap_err();
        assert_eq!(refusal.code, "domain_handler_rejected");
        assert_eq!(refusal.message, "订单结构不合法");
        assert_eq!(
            refusal.context[0].details,
            json!({"handler":"shop.order.validate","handler_code":"order_invalid"})
        );
        // A handler that fails without a code of its own is still the handler's answer.
        for data in [
            json!({"code":"handler_failed","refused":true}),
            json!({"refused":true}),
            json!({"code":"Not Snake","refused":true}),
        ] {
            let failed = worker(json!({"code":-32000,"message":"boom","data":data})).unwrap_err();
            assert_eq!(failed.code, "domain_handler_rejected", "{data}");
            assert_eq!(
                failed.context[0].details["handler_code"], "handler_failed",
                "{data}"
            );
        }
        // The entry, the bootstrap and the transport are the kernel's to report.
        let broken = worker(json!({"code":-32000,"message":"the entry has no handler x",
            "data":{"code":"worker_failed"}}))
        .unwrap_err();
        assert_eq!(broken.code, "domain_worker_failed");
        assert!(broken.message.contains("the entry has no handler x"));
        assert!(
            worker::answer(json!({"jsonrpc":"2.0","id":"2","result":{}}), "1", None)
                .unwrap_err()
                .code
                == "domain_worker_failed"
        );
        assert!(
            worker::answer(json!({"jsonrpc":"2.0","id":"1"}), "1", None)
                .unwrap_err()
                .code
                == "domain_worker_failed"
        );
        assert_eq!(
            worker::answer(
                json!({"jsonrpc":"2.0","id":"1","result":{"ok":true}}),
                "1",
                None
            )
            .unwrap(),
            json!({"ok":true})
        );
    }

    #[test]
    fn a_domain_tool_names_a_handler_of_its_package() {
        let record = |data: Value| {
            serde_json::from_value(json!({
                "id": "sample.tool:1", "type": "tool", "definition_id": "sample.tool",
                "scope": "global", "name": "Tool", "version": 1, "supersedes": null,
                "content_hash": "hash", "refs": {}, "data": data, "immutable": false,
                "revision": 1, "created_at": 0,
            }))
            .unwrap()
        };
        let schema = json!({"type": "object"});
        let domain = |qualified_name: &str, handler: Option<&str>| {
            record(
                json!({"qualified_name": qualified_name, "implementation": "domain",
                "handler": handler, "input_schema": schema, "output_schema": schema}),
            )
        };
        let manifest: Manifest = serde_json::from_value(json!({
            "format": 2, "id": "sample", "version": "1", "domain_protocol": 3,
            "files": {},
            "runtime": {"entry": ENTRY, "handlers": {"sample.echo": {
                "input_schema": schema, "output_schema": schema}}},
        }))
        .unwrap();
        check_tools(
            "sample.",
            &manifest,
            &[domain("sample.echo", Some("sample.echo"))],
        )
        .unwrap();
        for (tool, code) in [
            (domain("sample.echo", Some("sample.missing")), "blocked"),
            (domain("sample.echo", None), "blocked"),
            (domain("other.echo", Some("sample.echo")), "blocked"),
            // The single entry point of the baseline is gone with its platform handler.
            (
                record(
                    json!({"qualified_name": "domain.read", "implementation": "platform",
                    "input_schema": schema, "output_schema": schema}),
                ),
                "handler_unsupported",
            ),
        ] {
            let error = check_tools("sample.", &manifest, &[tool]).unwrap_err();
            assert_eq!(error.code, code);
        }
        check_tools(
            "sample.",
            &manifest,
            &[record(
                json!({"qualified_name": "workflow.inspect", "implementation": "platform",
                "input_schema": schema, "output_schema": schema}),
            )],
        )
        .unwrap();
    }

    #[test]
    fn the_software_verifier_describes_the_kernel_s_fact() {
        // A package states the shape of a fact in its verifier's input Schema. The kernel's
        // fact has to fit it, with and without the optional bindings, and nothing else may
        // be in a fact.
        crate::factory_bundle::initialize().unwrap();
        let mut original = zip::ZipArchive::new(Cursor::new(SOFTWARE)).unwrap();
        let mut body = Vec::new();
        original
            .by_name("manifest.json")
            .unwrap()
            .read_to_end(&mut body)
            .unwrap();
        let manifest: Value = serde_json::from_slice(&body).unwrap();
        let schema = &manifest["runtime"]["handlers"]["software-development.delivery.authorize"]["input_schema"]
            ["properties"]["facts"]["additionalProperties"];
        let validator = jsonschema::options().offline().build(schema).unwrap();
        let bound = devdesk_core::EvidenceFact {
            step: "review".into(),
            execution_id: "execution".into(),
            input_digest: "a".repeat(64),
            output_digest: "b".repeat(64),
            workspace_revision: Some("c".repeat(40)),
            result: json!({"decision": "pass"}),
            platform_operation: Some("git.source.publish".into()),
            platform_call_id: Some("call".into()),
            human_confirmation: Some("confirmation".into()),
        };
        assert!(validator.is_valid(&json!(bound)), "{bound:?}");
        let sealed = devdesk_core::EvidenceFact {
            workspace_revision: None,
            platform_operation: None,
            platform_call_id: None,
            human_confirmation: None,
            ..bound
        };
        assert!(validator.is_valid(&json!(sealed)), "{sealed:?}");
        let mut invented = json!(sealed);
        invented["invented"] = json!(true);
        assert!(!validator.is_valid(&invented));
        let mut headless = json!(sealed);
        headless.as_object_mut().unwrap().remove("execution_id");
        assert!(!validator.is_valid(&headless));
    }

    #[test]
    fn a_package_must_speak_the_host_format_and_protocol() {
        for (pointer, value) in [("/format", json!(1)), ("/domain_protocol", json!(1))] {
            let error =
                software(|manifest| *manifest.pointer_mut(pointer).unwrap() = value.clone())
                    .unwrap_err();
            assert_eq!(error.code, "domain_protocol_unsupported", "{pointer}");
        }
    }

    #[test]
    fn requirements_name_what_the_host_lacks() {
        for (field, value, code) in [
            ("host", json!("999.0.0"), "host_version_unsupported"),
            (
                "handlers",
                json!(["workflow.teleport"]),
                "handler_unsupported",
            ),
            (
                "extensions",
                json!(["engineering.git/1", "engineering.git/9"]),
                "extension_unavailable",
            ),
            ("rpc", json!(["query.nowhere"]), "rpc_unsupported"),
        ] {
            let error =
                software(|manifest| manifest["requires"][field] = value.clone()).unwrap_err();
            assert_eq!(error.code, code, "{field}");
        }
    }

    #[test]
    fn the_configuration_bundle_manifest_is_a_bundle_manifest() {
        crate::factory_bundle::initialize().unwrap();
        let mut original = zip::ZipArchive::new(Cursor::new(SOFTWARE)).unwrap();
        let mut files = BTreeMap::new();
        for index in 0..original.len() {
            let mut entry = original.by_index(index).unwrap();
            let mut body = Vec::new();
            entry.read_to_end(&mut body).unwrap();
            files.insert(entry.name().to_owned(), body);
        }
        let mut bundle: Value =
            serde_json::from_slice(&files["configurations/manifest.json"]).unwrap();
        // The package lists every source type, as the factory bundle does, and
        // organizes configuration sources into catalog subdirectories.
        assert_eq!(bundle["types"].as_object().unwrap().len(), 15);
        for (kind, prefix) in [
            ("role", "roles/"),
            ("skill", "skills/"),
            ("spec", "specs/"),
            ("delivery_type", "deliveries/"),
            ("workflow", "workflows/"),
            ("standard", "standards/"),
            ("capability", "capabilities/"),
            ("agent", "agents/"),
            ("tool", "tools/"),
        ] {
            let entries = bundle["types"][kind].as_array().unwrap();
            assert!(!entries.is_empty(), "expected entries for {kind}");
            assert!(
                entries
                    .iter()
                    .all(|entry| entry.as_str().unwrap().starts_with(prefix)),
                "{kind} entries should stay under {prefix}: {entries:?}"
            );
        }
        bundle["types"].as_object_mut().unwrap().remove("sandbox");
        files.insert(
            "configurations/manifest.json".into(),
            serde_json::to_vec(&bundle).unwrap(),
        );
        let error = Package::read(&zip(files), None).map(|_| ()).unwrap_err();
        assert_eq!(error.code, "invalid_domain_package");
    }

    #[test]
    fn an_active_contract_allows_presentation_and_new_sources_but_fences_workers() {
        let source = "configurations/roles/sample.role-v1.json";
        let manifest = json!({
            "format":2, "id":"sample", "version":"1", "domain_protocol":3,
            "runtime":{"entry":ENTRY,"handlers":{"sample.read":handler(None)}},
        });
        let mut previous = Package::read(&archive(manifest.clone(), &[]), None).unwrap();
        previous
            .manifest
            .files
            .insert(source.into(), "original".into());
        let mut update = Package::read(&archive(manifest, &[]), None).unwrap();
        update
            .manifest
            .files
            .insert(source.into(), "original".into());
        update.manifest.files.insert(
            "configurations/roles/sample.role-v2.json".into(),
            "new".into(),
        );
        update
            .manifest
            .files
            .insert("ui/web/page.mjs".into(), "new".into());
        assert!(update.retains_active_contract(&previous));
        update
            .manifest
            .files
            .insert(ENTRY.into(), "changed worker".into());
        assert!(!update.retains_active_contract(&previous));
        update
            .manifest
            .files
            .insert(ENTRY.into(), previous.manifest.files[ENTRY].clone());
        update.manifest.files.remove(source);
        assert!(!update.retains_active_contract(&previous));
    }

    #[test]
    fn a_presentation_target_marks_at_most_one_home() {
        let page = |(id, home): (&str, bool)| json!({"contribution": id, "entry": "ui/web/page.mjs", "export": "Page", "home": home});
        let package = |bindings: Value| {
            archive(
                json!({
                    "format": 2, "id": "sample", "version": "1", "domain_protocol": 3,
                    "runtime": {"entry": ENTRY, "handlers": {"sample.read": handler(None)}},
                    "ui": {"contributions": "ui/contributions.json", "targets": [
                        {"renderer": "web.react", "sdk": 1, "bindings": bindings}]},
                }),
                &[
                    ("ui/web/page.mjs", b"export function Page() {}"),
                    ("ui/contributions.json", br#"[{"id":"sample.first","title":"First","kind":"page","context":"project","query":"sample.read","fields":[]},{"id":"sample.second","title":"Second","kind":"page","context":"project","query":"sample.read","fields":[]}]"#),
                ],
            )
        };
        for bindings in [
            json!([page(("sample.first", false)), page(("sample.second", true))]),
            json!([page(("sample.first", true)), page(("sample.second", false))]),
        ] {
            Package::read(&package(bindings), None).unwrap();
        }
        let error = Package::read(
            &package(json!([
                page(("sample.first", true)),
                page(("sample.second", true))
            ])),
            None,
        )
        .map(|_| ())
        .unwrap_err();
        assert_eq!(error.code, "blocked");
    }

    #[test]
    fn engineering_capabilities_need_a_declared_extension_group() {
        for groups in [
            json!([]),
            json!(["engineering.tests/1"]),
            json!(["engineering.git/1"]),
        ] {
            let error = software(|manifest| manifest["requires"]["extensions"] = groups.clone())
                .unwrap_err();
            assert_eq!(error.code, "extension_unavailable", "{groups}");
        }
        // Without any bound hook, a published engineering tool still needs its group.
        let error = software(|manifest| {
            manifest["extensions"]
                .as_object_mut()
                .unwrap()
                .remove("engineering.tests/1");
            manifest["requires"]["extensions"] = json!(["engineering.git/1"]);
        })
        .unwrap_err();
        assert!(
            error.message.contains("engineering.tests/1"),
            "the published tool still needs the group: {}",
            error.message
        );
    }

    #[test]
    fn a_package_that_requires_an_extension_group_is_given_its_tools() {
        devdesk_engineering::register();
        crate::factory_bundle::initialize().unwrap();
        let temporary = tempfile::tempdir().unwrap();
        let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
        let installed = packages.install(SOFTWARE).unwrap();
        let digest = installed["digest"].as_str().unwrap();
        {
            let db = packages.db.lock().unwrap();
            db.execute(
                "INSERT INTO enabled_domains(domain_id, digest, epoch) VALUES('software-development', ?, 1)",
                [digest],
            )
            .unwrap();
            db.execute(
                "UPDATE domain_epoch_clock SET epoch=1, primary_domain='software-development' WHERE singleton=1",
                [],
            )
            .unwrap();
        }
        let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
        let tools = packages
            .extension_sources_for(Some("software-development"))
            .unwrap();
        let mut handlers: Vec<_> = tools
            .iter()
            .map(|tool| {
                (
                    tool.id.as_str(),
                    tool.data["qualified_name"].as_str().unwrap(),
                )
            })
            .collect();
        handlers.sort();
        assert_eq!(
            handlers,
            [
                ("engineering-tool-checkpoint:2", "workspace.checkpoint"),
                ("engineering-tool-delivery-merge:2", "git.delivery.merge"),
                ("engineering-tool-delivery-open:3", "git.delivery.open"),
                ("engineering-tool-project-tests:3", "tests.project"),
                ("engineering-tool-source-publish:2", "git.source.publish"),
                ("engineering-tool-target:2", "workspace.target"),
                ("engineering-tool-tests-run:3", "tests.run"),
                ("engineering-tool-workspace-current:2", "workspace.current"),
            ]
        );
        // A package that requires no group is given none of them, even while software-development stays enabled concurrently.
        let plain = archive(
            json!({
                "format": 2, "id": "sample", "version": "1", "domain_protocol": 3,
                "requires": {}, "extensions": {},
                "runtime": {"entry": ENTRY, "handlers": {"sample.read": handler(None)}},
            }),
            &[],
        );
        let installed = packages.install(&plain).unwrap();
        let other = installed["digest"].as_str().unwrap();
        {
            let db = packages.db.lock().unwrap();
            db.execute(
                "INSERT INTO enabled_domains(domain_id, digest, epoch) VALUES('sample', ?, 2)",
                [other],
            )
            .unwrap();
            db.execute(
                "UPDATE domain_epoch_clock SET epoch=2, primary_domain='sample' WHERE singleton=1",
                [],
            )
            .unwrap();
        }
        let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
        assert!(
            packages
                .extension_sources_for(Some("sample"))
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            packages
                .extension_sources_for(Some("software-development"))
                .unwrap()
                .len(),
            8
        );
    }

    #[test]
    fn project_hooks_and_resources_follow_the_bound_package() {
        let temporary = tempfile::tempdir().unwrap();
        let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
        let installed = packages.install(&bound()).unwrap();
        let package_digest = installed["digest"].as_str().unwrap();
        let project = Uuid::new_v4().to_string();
        {
            let db = packages.db.lock().unwrap();
            db.execute(
                "INSERT INTO enabled_domains(domain_id, digest, epoch) VALUES('sample', ?, 1)",
                [package_digest],
            )
            .unwrap();
            db.execute(
                "UPDATE domain_epoch_clock SET epoch=1, primary_domain='sample' WHERE singleton=1",
                [],
            )
            .unwrap();
            db.execute(
                "INSERT INTO domain_projects VALUES(?,?)",
                params![project, package_digest],
            )
            .unwrap();
        }
        let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
        let outsider = Uuid::new_v4().to_string();
        assert!(packages.has_hook(&project, GIT, "worktree_branch").unwrap());
        assert!(
            !packages
                .has_hook(&project, GIT, "pull_request_creation")
                .unwrap()
        );
        assert!(
            !packages
                .has_hook(&outsider, GIT, "worktree_branch")
                .unwrap()
        );
        assert_eq!(
            packages
                .resource(&project, TESTS, "reporters", "node_test")
                .unwrap(),
            Some((digest(&b"// reporter"[..]), "// reporter".to_owned()))
        );
        assert_eq!(
            packages
                .resource(&outsider, TESTS, "reporters", "node_test")
                .unwrap(),
            None
        );
    }

    #[test]
    fn metadata_index_serves_project_allowed_sources_without_reading_zip() {
        devdesk_engineering::register();
        crate::factory_bundle::initialize().unwrap();
        let temporary = tempfile::tempdir().unwrap();
        let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
        let installed = packages.install(SOFTWARE).unwrap();
        let package_digest = installed["digest"].as_str().unwrap();
        assert_eq!(packages.installed().unwrap()[0]["runtime"], ".mjs");
        packages
            .db
            .lock()
            .unwrap()
            .execute(
                "UPDATE domain_package_metadata SET summary=json_remove(summary,'$.runtime') WHERE digest=?",
                [package_digest],
            )
            .unwrap();
        drop(packages);
        let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
        let project = Uuid::new_v4().to_string();
        {
            let db = packages.db.lock().unwrap();
            db.execute(
                "INSERT INTO domain_projects VALUES(?,?)",
                params![&project, package_digest],
            )
            .unwrap();
            // Corrupt the stored ZIP bytes: metadata lookup must succeed purely via SQL index.
            db.execute(
                "UPDATE domain_packages SET zip=X'00010203' WHERE digest=?",
                [package_digest],
            )
            .unwrap();
        }
        let (_, namespace, tools) = packages.project_allowed_domain_sources(&project).unwrap();
        assert_eq!(namespace.as_deref(), Some("software-development."));
        assert!(tools.contains("engineering-tool-tests-run"));
        assert!(tools.contains("engineering-tool-source-publish"));
        assert_eq!(packages.installed().unwrap()[0]["runtime"], ".mjs");
    }

    #[test]
    fn multiple_domains_run_concurrently_with_independent_epochs_and_locks() {
        let temporary = tempfile::tempdir().unwrap();
        let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
        let make = |id: &str, version: &str| {
            archive(
                json!({
                    "format": 2, "id": id, "version": version, "domain_protocol": 3,
                    "requires": {}, "extensions": {},
                    "runtime": {"entry": ENTRY, "handlers": {format!("{id}.read"): handler(None)}},
                }),
                &[(
                    "ui/web/page.mjs",
                    format!("export const id = '{id}@{version}';").as_bytes(),
                )],
            )
        };
        let mut epochs = BTreeMap::new();
        let mut digests = BTreeMap::new();
        for id in ["domain-a", "domain-b", "domain-c", "domain-d"] {
            let (digest, epoch) = packages.activate_for_test(&make(id, "1.0.0")).unwrap();
            epochs.insert(id, epoch);
            digests.insert(id, digest);
        }
        assert_eq!(packages.epoch(), 4);
        let status = packages.status();
        assert_eq!(status["domains"].as_array().unwrap().len(), 4);
        // Every domain's asset is served under its own (domain_id, epoch, digest) concurrently.
        for id in ["domain-a", "domain-b", "domain-c", "domain-d"] {
            let bytes = packages
                .asset(id, epochs[id], &digests[id], "ui/web/page.mjs")
                .unwrap();
            assert_eq!(
                String::from_utf8(bytes).unwrap(),
                format!("export const id = '{id}@1.0.0';")
            );
        }
        // Holding domain-a's read lock does NOT block deactivating/upgrading domain-b!
        let slot_a = packages.slot("domain-a");
        let _read_guard_a = slot_a.state.read().unwrap();
        let new_epoch = packages
            .deactivate(&digests["domain-b"], epochs["domain-b"], true, |_| Ok(()))
            .unwrap();
        assert_eq!(new_epoch, 5);
        // domain-a, domain-c, domain-d keep their original epochs valid and assets accessible.
        assert!(
            packages
                .check_epoch_for(Some("domain-a"), epochs["domain-a"])
                .is_ok()
        );
        assert!(
            packages
                .check_epoch_for(Some("domain-c"), epochs["domain-c"])
                .is_ok()
        );
        assert!(
            packages
                .check_epoch_for(Some("domain-d"), epochs["domain-d"])
                .is_ok()
        );
        assert!(
            packages
                .check_epoch_for(Some("domain-b"), epochs["domain-b"])
                .is_err()
        );
        assert!(
            packages
                .asset(
                    "domain-b",
                    epochs["domain-b"],
                    &digests["domain-b"],
                    "ui/web/page.mjs"
                )
                .is_none()
        );
        assert!(
            packages
                .asset(
                    "domain-c",
                    epochs["domain-c"],
                    &digests["domain-c"],
                    "ui/web/page.mjs"
                )
                .is_some()
        );
    }

    #[test]
    fn installed_domain_can_resolve_an_exact_removed_factory_harness() {
        factory_bundle::initialize().unwrap();
        let mut harness = serde_json::from_str::<SourceDefinition>(include_str!(
            "../../../kernel/core/harnesses/builtin-harness-zcode-managed-v3.json"
        ))
        .unwrap()
        .into_record()
        .unwrap();
        let historical_ref = "builtin-harness-zcode-managed:1";
        harness.id = historical_ref.into();
        harness.version = 1;
        let capability = SourceDefinition {
            r#type: "capability".into(),
            identity: "test.domain-capability".into(),
            revision: 1,
            name: "Historical reviewer capability".into(),
            scope: Scope::global(),
            refs: References::from([
                ("model_ref".into(), json!("builtin-model-glm-5-3:1")),
                ("harness_ref".into(), json!(historical_ref)),
                ("skills".into(), json!([])),
                ("tools".into(), json!([])),
            ]),
            data: json!({}),
        }
        .into_record()
        .unwrap();
        let bundle = ConfigurationBundle {
            bundle_version: "test".into(),
            types: BTreeMap::new(),
            usage_index: configuration_usage_index(std::slice::from_ref(&capability)).unwrap(),
            entries: vec![capability],
            archived_sources: Default::default(),
            defaults: json!({}),
            hash: String::new(),
        };
        let mut catalog = ProjectState {
            governance: vec![harness.clone()],
            ..Default::default()
        };
        assert!(validate_domain_configuration("test.", &bundle, &[], None).is_err());
        assert!(validate_domain_configuration("test.", &bundle, &[], Some(&catalog)).is_err());
        let membership = json!({
            "kind":"harness", "generation":1, "template_key":historical_ref,
            "source_hash":template_source_hash(&harness),
        });
        catalog.governance.push(ConfigurationRecord {
            id: "test-membership".into(),
            r#type: "template_catalog_member".into(),
            definition_id: historical_ref.into(),
            content_hash: content_digest(&References::new(), &membership),
            refs: References::new(),
            data: membership,
            ..harness
        });
        assert!(validate_domain_configuration("test.", &bundle, &[], Some(&catalog)).is_ok());
    }
}
