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

mod storage;
mod worker;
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    styles: Vec<String>,
    bindings: Vec<Binding>,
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

pub(super) fn experience_domains(root: &Path) -> Result<(BTreeMap<Id, String>, Option<String>)> {
    let path = root.join("domain-packages.sqlite3");
    if !path.exists() {
        return Ok((BTreeMap::new(), None));
    }
    reject_symlink(&path)?;
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(storage)?;
    let active = db
        .query_row(
            "SELECT p.id FROM active_domain a
             JOIN domain_packages p ON p.digest=a.digest WHERE a.singleton=1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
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
    Ok((projects, active))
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
                jsonschema::options()
                    .offline()
                    .build(&entity.schema)
                    .map_err(|_| invalid("领域对象 Schema 不可用"))?;
            }
        }
        if let Some(runtime) = &manifest.runtime
            && (!runtime.entry.starts_with("runtime/")
                || !runtime.entry.ends_with(".mjs")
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
                                && handler.core.as_deref() == declared.core
                        }),
                    "领域钩子需要声明输入输出的处理器，并使用该钩子要求的内核输入",
                )?;
            }
            for (collection, entries) in &extension.resources {
                require(
                    group.resources.contains(&collection.as_str()),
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
        })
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

struct Active {
    epoch: u64,
    package: Option<Arc<Package>>,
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

/// Serializes only activation lifecycle. Invocations pin their read lease until
/// the bounded worker exits so that deactivation cannot publish mid-operation.
pub struct DomainPackages {
    root: PathBuf,
    data_parent: PathBuf,
    db: Mutex<Connection>,
    active: RwLock<Active>,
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
             CREATE TABLE IF NOT EXISTS domain_package_identities(
                digest TEXT PRIMARY KEY, id TEXT NOT NULL);
             INSERT OR IGNORE INTO domain_package_identities SELECT digest,id FROM domain_packages;
             CREATE TABLE IF NOT EXISTS domain_projects(
                project TEXT PRIMARY KEY, digest TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS domain_projects_digest ON domain_projects(digest);
             CREATE TABLE IF NOT EXISTS active_domain(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                epoch INTEGER NOT NULL, digest TEXT REFERENCES domain_packages(digest));
             INSERT OR IGNORE INTO active_domain VALUES(1,0,NULL);",
        )
        .map_err(storage)?;
        db.execute_batch(storage::SCHEMA).map_err(storage)?;
        storage::restore_package_identities(&db)?;
        let (mut epoch, installed_digest, domain, archive): (
            u64,
            Option<String>,
            Option<String>,
            Option<Vec<u8>>,
        ) = db
            .query_row(
                "SELECT a.epoch, a.digest, p.id, p.zip FROM active_domain a
             LEFT JOIN domain_packages p ON p.digest=a.digest WHERE singleton=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .map_err(storage)?;
        let available = domain
            .as_deref()
            .map_or(Ok(()), |id| storage::require_configured_storage(&db, id));
        let package = match available {
            Ok(()) => {
                let package = archive
                    .as_deref()
                    .map(|bytes| Package::read(bytes, Some(root)))
                    .transpose()?
                    .map(Arc::new);
                if package.as_ref().map(|p| &p.digest) != installed_digest.as_ref() {
                    return Err(err("storage", "活动领域包摘要与存储内容不符"));
                }
                if let Some(package) = &package
                    && let Err(error) = storage::recover_configured_projects(
                        &db,
                        root,
                        data_parent,
                        &package.manifest.id,
                    )
                {
                    eprintln!(
                        "{}",
                        json!({"type":"domain_project_recovery_failed","domain":package.manifest.id,
                            "reason":error.code,"message":error.message})
                    );
                }
                package
            }
            Err(error) if error.code == DOMAIN_STORAGE_UNAVAILABLE => {
                epoch = next_epoch(epoch)?;
                db.execute(
                    "UPDATE active_domain SET epoch=?,digest=NULL WHERE singleton=1",
                    [epoch],
                )
                .map_err(storage)?;
                eprintln!(
                    "{}",
                    json!({"type":"domain_startup_fallback","domain":domain,
                        "epoch":epoch,"reason":error.code,"message":error.message})
                );
                None
            }
            Err(error) => return Err(error),
        };
        Ok(Self {
            root: root.into(),
            data_parent: data_parent.into(),
            db: Mutex::new(db),
            active: RwLock::new(Active { epoch, package }),
        })
    }

    pub fn epoch(&self) -> u64 {
        self.active.read().unwrap().epoch
    }

    pub fn status(&self) -> Value {
        let active = self.active.read().unwrap();
        let package = active.package.as_deref();
        json!({
            "epoch":active.epoch,
            "active":package.map(|p| p.summary()),
            "contributions":package.map(|p| &p.contributions),
            "targets":package.and_then(|p| p.manifest.ui.as_ref()).map(|ui| &ui.targets),
            "sources":package.map(|p| p.sources.as_ref()),
            "agent_workflows":package.map(|p| &p.agent_workflows),
            "defaults":package.map(|p| &p.defaults),
            "project_connection":package.and_then(|p| p.runtime()).and_then(|r| r.project_connection.as_deref()),
            "entity_types":package.map(|p| &p.entity_types),
        })
    }

    pub fn installed(&self) -> Result<Value> {
        let db = self.db.lock().unwrap();
        let mut query = db
            .prepare("SELECT digest,id,version FROM domain_packages ORDER BY id,version")
            .map_err(storage)?;
        let rows = query
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        Ok(json!(
            rows.into_iter()
                .map(|(digest, id, version)| json!({"digest":digest,"id":id,"version":version}))
                .collect::<Vec<_>>()
        ))
    }

    pub fn install(&self, bytes: &[u8]) -> Result<Value> {
        let package = Package::read(bytes, None)?;
        let mut db = self.db.lock().unwrap();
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
        // Project membership outlives the installed archive.
        tx.execute(
            "INSERT INTO domain_package_identities VALUES(?,?) ON CONFLICT(digest) DO UPDATE SET id=excluded.id",
            params![package.digest, package.manifest.id],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        Ok(package.summary())
    }

    pub fn activate(
        &self,
        digest: &str,
        expected: u64,
        prepare: impl FnOnce(Vec<String>) -> Result<()>,
        quiescent: impl FnOnce(Vec<String>) -> Result<()>,
    ) -> Result<u64> {
        check_epoch(expected, self.epoch())?;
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
        let id = &package.manifest.id;
        if let Some(runtime) = package.runtime() {
            worker::describe(&package, runtime)?;
        }
        // Reopening a project can read the current domain lease.
        storage::recover_configured_projects(
            &self.db.lock().unwrap(),
            &self.root,
            &self.data_parent,
            id,
        )?;
        prepare(self.projects(id)?)?;
        let mut active = self.active.write().unwrap();
        check_epoch(expected, active.epoch)?;
        if active.package.as_ref().is_some_and(|p| p.digest == digest) {
            return Ok(active.epoch);
        }
        if let Some(previous) = &active.package
            && !package.retains_active_contract(previous)
        {
            quiescent(self.projects(&previous.manifest.id)?)?;
        }
        let db = self.db.lock().unwrap();
        let epoch = next_epoch(expected)?;
        db.execute(
            "UPDATE active_domain SET epoch=?,digest=? WHERE singleton=1",
            params![epoch, digest],
        )
        .map_err(storage)?;
        *active = Active {
            epoch,
            package: Some(package),
        };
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
        let mut active = self.active.write().unwrap();
        if active.package.as_ref().is_some_and(|p| p.digest == digest) {
            return Ok((digest, active.epoch));
        }
        let epoch = next_epoch(active.epoch)?;
        self.db
            .lock()
            .unwrap()
            .execute(
                "UPDATE active_domain SET epoch=?,digest=? WHERE singleton=1",
                params![epoch, &digest],
            )
            .map_err(storage)?;
        *active = Active {
            epoch,
            package: Some(package),
        };
        Ok((digest, epoch))
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn active_digest_for_test(&self) -> Option<String> {
        self.active
            .read()
            .unwrap()
            .package
            .as_ref()
            .map(|p| p.digest.clone())
    }

    pub fn deactivate(
        &self,
        digest: &str,
        expected: u64,
        uninstall: bool,
        quiescent: impl FnOnce(Vec<String>) -> Result<()>,
    ) -> Result<u64> {
        let mut active = self.active.write().unwrap();
        check_epoch(expected, active.epoch)?;
        let stopping = active.package.as_ref().filter(|p| p.digest == digest);
        if let Some(package) = stopping {
            quiescent(self.projects(&package.manifest.id)?)?;
        }
        let mut db = self.db.lock().unwrap();
        let tx = db.transaction().map_err(storage)?;
        let mut epoch = active.epoch;
        if stopping.is_some() {
            epoch = next_epoch(expected)?;
            tx.execute(
                "UPDATE active_domain SET epoch=?,digest=NULL WHERE singleton=1",
                [epoch],
            )
            .map_err(storage)?;
        }
        if uninstall {
            tx.execute("DELETE FROM domain_packages WHERE digest=?", [digest])
                .map_err(storage)?;
        }
        tx.commit().map_err(storage)?;
        if epoch != active.epoch {
            *active = Active {
                epoch,
                package: None,
            };
        }
        Ok(epoch)
    }

    pub fn check_epoch(&self, epoch: u64) -> Result<()> {
        check_epoch(epoch, self.epoch())
    }

    pub fn defaults_at(&self, epoch: u64) -> Result<Option<Value>> {
        let active = self.active.read().unwrap();
        check_epoch(epoch, active.epoch)?;
        Ok(active
            .package
            .as_ref()
            .map(|package| package.defaults.clone()))
    }

    pub fn contribution_projection(&self, epoch: u64, id: &str) -> Result<String> {
        let active = self.active.read().unwrap();
        check_epoch(epoch, active.epoch)?;
        let package = active
            .package
            .as_deref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        package
            .contributions
            .iter()
            .find(|item| item.id == id && item.projection)
            .map(|item| item.query.clone())
            .ok_or_else(|| err("method_not_found", "领域查询贡献未注册"))
    }

    /// Runs a handler of the active package. `store` is the project a handler with the
    /// `domain.entities` input reads; without one such a handler is refused.
    pub fn invoke(
        &self,
        epoch: u64,
        name: &str,
        input: Value,
        store: Option<EntitySource<'_>>,
    ) -> Result<Value> {
        let active = self.active.read().unwrap();
        check_epoch(epoch, active.epoch)?;
        let package = active
            .package
            .as_deref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        Self::run_handler(package, name, input, store)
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
        let active = self.active.read().unwrap();
        let package = self.require_project(&active, project)?;
        Self::run_handler(package, name, input, Some(store))
    }

    /// A page of the entities of `types` in `project`, which has to belong to the active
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
        let active = self.active.read().unwrap();
        check_epoch(epoch, active.epoch)?;
        let package = self.require_project(&active, project)?;
        let undeclared = types
            .iter()
            .filter(|kind| !package.entity_types.contains_key(*kind))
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

    /// The kernel's engineering tool definitions for projects of the active package: those
    /// of the extension groups the package requires. The package adopts them like its own
    /// sources; a package that requires no group gets none.
    pub fn extension_sources(&self) -> Result<Vec<ConfigurationRecord>> {
        let active = self.active.read().unwrap();
        let required = active
            .package
            .as_deref()
            .map(|package| package.manifest.requires.extensions.clone())
            .unwrap_or_default();
        drop(active);
        extension_tools(&required)
    }

    /// Whether the active package declared that it requires the extension `group`.
    pub fn required_extensions(&self) -> Result<Vec<String>> {
        Ok(self
            .active
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .package
            .as_deref()
            .map(|package| package.manifest.requires.extensions.clone())
            .unwrap_or_default())
    }

    pub fn requires(&self, group: &str) -> Result<bool> {
        Ok(self
            .active
            .read()
            .unwrap()
            .package
            .as_deref()
            .is_some_and(|package| {
                package
                    .manifest
                    .requires
                    .extensions
                    .iter()
                    .any(|required| required == group)
            }))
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

    /// The active package when `project` belongs to it. Project RPCs can already hold a
    /// read lease, so a concurrent switch fails the read instead of waiting on a nested one.
    fn bound_package(&self, project: &str) -> Result<Option<Arc<Package>>> {
        if self.project_domain(project)?.is_none() {
            return Ok(None);
        }
        let active = self
            .active
            .try_read()
            .map_err(|_| err("domain_busy", "领域正在切换，请重新读取"))?;
        self.require_project(&active, project)?;
        Ok(active.package.clone())
    }

    pub fn with_workflow<T>(
        &self,
        epoch: u64,
        (reference, mode, project): (&str, &str, Option<&str>),
        start: impl FnOnce(WorkflowPackage<'_>) -> Result<T>,
    ) -> Result<T> {
        let active = self.active.read().unwrap();
        check_epoch(epoch, active.epoch)?;
        let package = active
            .package
            .as_deref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        if let Some(project) = project {
            self.require_project(&active, project)?;
        }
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
        epoch: u64,
        connection: Option<&Value>,
        action: impl FnOnce(&str, &[ConfigurationRecord], Option<Value>) -> Result<T>,
    ) -> Result<T> {
        let active = self.active.read().unwrap();
        check_epoch(epoch, active.epoch)?;
        let package = active
            .package
            .as_deref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        let plan = connection
            .map(|input| {
                let handler = package
                    .runtime()
                    .and_then(|runtime| runtime.project_connection.as_deref())
                    .ok_or_else(|| err("unsupported", "活动领域没有声明项目连接处理器"))?;
                Self::run_handler(package, handler, input.clone(), None)
            })
            .transpose()?;
        action(&package.digest, &package.sources, plan)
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

    /// A directory view follows the committed pointer, including while the
    /// caller already pins an active domain for a project RPC.
    pub fn project_visibility(&self, domain_epoch: Option<u64>) -> Result<ProjectVisibility> {
        let db = self.db.lock().unwrap();
        let (active_digest, domain) = if let Some(expected) = domain_epoch {
            let (epoch, digest, domain): (u64, Option<String>, Option<String>) = db
                .query_row(
                    "SELECT a.epoch,a.digest,p.id FROM active_domain a
                     LEFT JOIN domain_packages p ON p.digest=a.digest WHERE a.singleton=1",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .map_err(storage)?;
            check_epoch(expected, epoch)?;
            (
                digest,
                Some(domain.ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?),
            )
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
        domain_epoch: Option<u64>,
    ) -> Result<(ProjectVisibility, Option<DomainConfigurationSources>)> {
        let Some(epoch) = domain_epoch else {
            return Ok((self.project_visibility(None)?, None));
        };
        // A project RPC may already pin the domain. Never wait for a second
        // lease while a switch is waiting to acquire the write lock.
        let active = self
            .active
            .try_read()
            .map_err(|_| err("domain_busy", "领域正在切换，请重新读取配置"))?;
        let visibility = self.project_visibility(Some(epoch))?;
        let sources = active
            .package
            .as_ref()
            .map(|package| {
                // The directory of a domain holds the package's sources and the engineering
                // tools the kernel gives it; otherwise a project's copy of those tools reads
                // as a source of a former generation.
                Ok(DomainConfigurationSources {
                    namespace: format!("{}.", package.manifest.id),
                    records: package.execution_sources()?.into(),
                    automation: package.automation_sources.clone(),
                    defaults: package.defaults.clone(),
                })
            })
            .transpose()?;
        Ok((visibility, sources))
    }

    /// The epoch of the active domain, when a domain is active.
    pub fn active_epoch(&self) -> Result<Option<u64>> {
        let active = self
            .active
            .try_read()
            .map_err(|_| err("domain_busy", "领域正在切换，请重试"))?;
        Ok(active.package.as_ref().map(|_| active.epoch))
    }

    /// The sources a command at global scope resolves against while a domain is active:
    /// the package's own and the engineering tools its groups provide. A project adopts
    /// them before it works; the global catalog adopts them the same way, on demand.
    pub fn active_sources(&self) -> Result<Vec<ConfigurationRecord>> {
        let active = self
            .active
            .try_read()
            .map_err(|_| err("domain_busy", "领域正在切换，请重试"))?;
        let Some(package) = active.package.as_ref() else {
            return Ok(Vec::new());
        };
        package.execution_sources()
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

    pub fn permits_project(&self, project: &str) -> Result<bool> {
        let active = self.active.read().unwrap();
        let saved = self.project_domain(project)?;
        Ok(saved.is_none_or(|domain| {
            active
                .package
                .as_ref()
                .is_some_and(|package| package.manifest.id == domain)
        }))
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

    pub fn project_package_namespace(&self, project: &str) -> Result<Option<String>> {
        Ok(self
            .project_domain(project)?
            .filter(|id| !id.is_empty())
            .map(|id| format!("{id}.")))
    }

    /// What a project may inherit from the global catalog: every known package id (to identify
    /// domain-owned copies), this project's own `{id}.` namespace, and the engineering tool
    /// identities its package's extension groups provide.
    pub fn project_allowed_domain_sources(
        &self,
        project: &str,
    ) -> Result<(Vec<String>, Option<String>, BTreeSet<String>)> {
        let package_ids = self.package_ids()?;
        let Some(domain) = self.project_domain(project)?.filter(|id| !id.is_empty()) else {
            return Ok((package_ids, None, BTreeSet::new()));
        };
        let extensions = {
            let active = self
                .active
                .try_read()
                .map_err(|_| err("domain_busy", "领域正在切换，请重试"))?;
            if let Some(package) = active
                .package
                .as_deref()
                .filter(|package| package.manifest.id == domain)
            {
                package.manifest.requires.extensions.clone()
            } else {
                drop(active);
                let archive: Option<Vec<u8>> = self
                    .db
                    .lock()
                    .unwrap()
                    .query_row(
                        "SELECT p.zip FROM domain_projects d
                         JOIN domain_packages p ON p.digest=d.digest
                         WHERE d.project=?",
                        [project],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(storage)?;
                match archive {
                    Some(bytes) => {
                        Package::read(&bytes, Some(&self.root))?
                            .manifest
                            .requires
                            .extensions
                    }
                    None => Vec::new(),
                }
            }
        };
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
        let active = self.active.read().unwrap();
        check_epoch(epoch, active.epoch)?;
        let package = self.require_project(&active, project)?;
        action(&package.digest)
    }

    pub fn entity_type(
        &self,
        project: &str,
        type_ref: &str,
    ) -> Result<Option<devdesk_core::ports::DomainEntityTypeSpec>> {
        let active = self.active.read().unwrap();
        let package = self.require_project(&active, project)?;
        Ok(package.entity_types.get(type_ref).map(|entity| {
            devdesk_core::ports::DomainEntityTypeSpec {
                package_digest: package.digest.clone(),
                schema: entity.schema.clone(),
                relations: entity.relations.clone(),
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
        let active = self.active.read().unwrap();
        check_epoch(epoch, active.epoch)?;
        let package = self.require_project(&active, project)?;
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
        write: impl FnOnce(&str, &BTreeMap<String, DomainRelation>) -> Result<Value>,
    ) -> Result<Value> {
        let active = self.active.read().unwrap();
        check_epoch(epoch, active.epoch)?;
        let package = self.require_project(&active, project)?;
        let entity = package
            .entity_types
            .get(reference)
            .ok_or_else(|| err("not_found", "活动包未声明此领域对象类型"))?;
        require(data.to_string().len() <= 16 * 1024, "领域对象数据超出预算")?;
        validate_exchange(Some(&entity.schema), data)?;
        write(&package.digest, &entity.relations)
    }

    /// Pins existing public project endpoints to the current domain.
    pub fn with_public_project<T>(
        &self,
        project: &str,
        epoch: Option<u64>,
        action: impl FnOnce(Option<u64>) -> Result<T>,
    ) -> Result<T> {
        let active = self.active.read().unwrap();
        let Some(saved) = self.project_domain(project)? else {
            drop(active);
            if epoch.is_some() {
                return Err(err("domain_inactive", "项目未绑定领域包"));
            }
            return action(None);
        };
        if active
            .package
            .as_ref()
            .is_none_or(|p| p.manifest.id != saved)
        {
            return Err(err("domain_inactive", "项目所属领域当前不可用"));
        }
        let epoch = epoch.ok_or_else(|| err("invalid_params", "领域项目请求需要 domain_epoch"))?;
        check_epoch(epoch, active.epoch)?;
        action(Some(epoch))
    }

    fn require_project<'a>(&self, active: &'a Active, project: &str) -> Result<&'a Package> {
        let package = active
            .package
            .as_deref()
            .ok_or_else(|| err("domain_inactive", "当前没有活动领域"))?;
        let saved = self.project_domain(project)?;
        require(
            saved.as_deref() == Some(&package.manifest.id),
            "项目不属于当前领域",
        )?;
        Ok(package)
    }

    pub fn asset(&self, epoch: u64, digest: &str, path: &str) -> Option<Vec<u8>> {
        let active = self.active.read().unwrap();
        if epoch != active.epoch
            || !path.starts_with("ui/web/")
            || !matches!(
                Path::new(path).extension().and_then(|e| e.to_str()),
                Some("js" | "mjs" | "css" | "png" | "jpg" | "webp")
            )
        {
            return None;
        }
        let package = active.package.as_ref().filter(|p| p.digest == digest)?;
        package.files.get(path).cloned()
    }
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
                "format": 2, "id": "sample", "version": "1", "domain_protocol": 2,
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
                    "format": 2, "id": "sample", "version": "1", "domain_protocol": 2,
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
            "format": 2, "id": "sample", "version": "1", "domain_protocol": 2,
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
            "format":2, "id":"sample", "version":"1", "domain_protocol":2,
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
                    "format": 2, "id": "sample", "version": "1", "domain_protocol": 2,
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
                "UPDATE active_domain SET epoch=1,digest=? WHERE singleton=1",
                [digest],
            )
            .unwrap();
        }
        let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
        let tools = packages.extension_sources().unwrap();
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
        // A package that requires no group is given none of them.
        let plain = archive(
            json!({
                "format": 2, "id": "sample", "version": "1", "domain_protocol": 2,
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
                "UPDATE active_domain SET epoch=2,digest=? WHERE singleton=1",
                [other],
            )
            .unwrap();
        }
        let packages = DomainPackages::open(temporary.path(), temporary.path()).unwrap();
        assert!(packages.extension_sources().unwrap().is_empty());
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
                "UPDATE active_domain SET epoch=1,digest=? WHERE singleton=1",
                [package_digest],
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
