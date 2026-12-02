//! Packaged resources are an adapter concern; application validation remains in core.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
include!(concat!(env!("OUT_DIR"), "/template_files.rs"));
include!(concat!(env!("OUT_DIR"), "/engineering_files.rs"));
fn resource(path: &str) -> Result<&'static str> {
    require(
        !path.is_empty()
            && Path::new(path)
                .components()
                .all(|p| matches!(p, std::path::Component::Normal(_))),
        "模板资源路径越界",
    )?;
    TEMPLATE_FILES
        .iter()
        .find(|(p, _)| *p == path)
        .map(|(_, v)| *v)
        .ok_or_else(|| err("invalid_template", format!("缺少模板文件 {path}")))
}
pub fn initialize() -> Result<()> {
    let _span = performance::Span::new("factory.initialize");
    devdesk_core::install_driver_capabilities(harness::driver_capability_registry())?;
    static READY: std::sync::OnceLock<Result<()>> = std::sync::OnceLock::new();
    READY
        .get_or_init(|| {
            let bundle = read_bundle(resource)?;
            devdesk_core::install_configuration_bundle(bundle)
        })
        .clone()
}
/// The engineering extension's bundle. The kernel embeds it like the factory bundle, but
/// it is not installed for everyone: a project gets its tools when the domain package it
/// belongs to requires one of the groups they belong to.
pub fn engineering_bundle() -> Result<&'static devdesk_core::ConfigurationBundle> {
    static BUNDLE: std::sync::OnceLock<Result<devdesk_core::ConfigurationBundle>> =
        std::sync::OnceLock::new();
    BUNDLE
        .get_or_init(|| {
            read_bundle(|path| {
                ENGINEERING_FILES
                    .iter()
                    .find(|(name, _)| *name == path)
                    .map(|(_, body)| *body)
                    .ok_or_else(|| err("invalid_template", format!("缺少工程扩展文件 {path}")))
            })
        })
        .as_ref()
        .map_err(|error| error.clone())
}

pub(crate) fn read_bundle<'a>(
    resource: impl Fn(&str) -> Result<&'a str>,
) -> Result<devdesk_core::ConfigurationBundle> {
    let manifest: Value = serde_json::from_str(resource("manifest.json")?).map_err(storage)?;
    let types: BTreeMap<String, Vec<String>> =
        serde_json::from_value(manifest["types"].clone()).map_err(storage)?;
    let archived_sources: BTreeSet<Id> = manifest
        .get("archived_sources")
        .map(|value| serde_json::from_value(value.clone()).map_err(storage))
        .transpose()?
        .unwrap_or_default();
    let mut entries = Vec::new();
    let mut keys = BTreeSet::new();
    let mut hashed = BTreeMap::new();
    for (kind, paths) in &types {
        for path in paths {
            let body = resource(path)?;
            hashed.insert(path.clone(), body.to_owned());
            let mut source: SourceDefinition = serde_json::from_str(body).map_err(storage)?;
            require(source.r#type == *kind, "资源分类与类型不一致")?;
            let object = source
                .data
                .as_object_mut()
                .ok_or_else(|| err("invalid_template", "配置正文必须为对象"))?;
            let fields: Vec<_> = object
                .keys()
                .filter(|k| k.ends_with("_file"))
                .cloned()
                .collect();
            for field in fields {
                let filename = object
                    .remove(&field)
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .ok_or_else(|| err("invalid_template", "正文文件引用无效"))?;
                let file = Path::new(path).parent().unwrap().join(filename);
                let name = file
                    .to_str()
                    .ok_or_else(|| err("invalid_template", "无效资源路径"))?;
                let text = resource(name)?;
                hashed.insert(name.to_owned(), text.to_owned());
                object.insert(field.trim_end_matches("_file").into(), json!(text));
            }
            let record = source.into_record()?;
            require(keys.insert(record.id.clone()), "源定义修订重复")?;
            entries.push(record);
        }
    }
    let defaults: Value = serde_json::from_str(resource(
        manifest["defaults"]
            .as_str()
            .ok_or_else(|| err("invalid_template", "默认清单缺失"))?,
    )?)
    .map_err(storage)?;
    let usage_path = manifest["usage_index"]
        .as_str()
        .ok_or_else(|| err("invalid_template", "缺少引用索引"))?;
    let usage: Value = serde_json::from_str(resource(usage_path)?).map_err(storage)?;
    let usage_index: ConfigurationUsageIndex =
        serde_json::from_value(usage["references"].clone()).map_err(storage)?;
    require(
        archived_sources.is_subset(&keys),
        "归档出厂修订必须存在于包中",
    )?;
    let mut contents = json!({"sources":hashed,"defaults":defaults,"usage_index":usage});
    if !archived_sources.is_empty() {
        contents["archived_sources"] = json!(archived_sources);
    }
    let hash = configuration_hash(&contents);
    Ok(devdesk_core::ConfigurationBundle {
        bundle_version: manifest["bundle_version"]
            .as_str()
            .ok_or_else(|| err("invalid_template", "缺少包标签"))?
            .into(),
        types,
        entries,
        archived_sources,
        defaults,
        usage_index,
        hash,
    })
}
/// Packaged defaults are ordinary source data, also usable before a dataset is initialized.
pub(crate) fn packaged_harness(provider: HarnessProvider) -> Result<ConfigurationRecord> {
    let manifest: Value = serde_json::from_str(resource("manifest.json")?).map_err(storage)?;
    let archived = manifest["archived_sources"].as_array();
    for path in manifest["types"]["harness"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let source: SourceDefinition =
            serde_json::from_str(resource(path.as_str().unwrap())?).map_err(storage)?;
        if source.data["provider"] == provider.as_str() {
            let record = source.into_record()?;
            if !archived.is_some_and(|entries| entries.iter().any(|id| id == &record.id)) {
                return Ok(record);
            }
        }
    }
    Err(err("configuration_required", "默认 Harness 缺失"))
}
pub fn packaged_runtime(provider: HarnessProvider) -> Result<ExecutionRecipe> {
    let manifest: Value = serde_json::from_str(resource("manifest.json")?).map_err(storage)?;
    let defaults: Value = serde_json::from_str(resource(
        manifest["defaults"]
            .as_str()
            .ok_or_else(|| err("invalid_template", "默认清单缺失"))?,
    )?)
    .map_err(storage)?;
    let selected = defaults["sandbox_ref"]
        .as_str()
        .ok_or_else(|| err("configuration_required", "默认 Sandbox 缺失"))?;
    let sandbox = manifest["types"]["sandbox"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|path| {
            let source =
                serde_json::from_str::<SourceDefinition>(resource(path.as_str()?).ok()?).ok()?;
            (format!("{}:{}", source.identity, source.revision) == selected).then_some(source)
        })
        .ok_or_else(|| err("configuration_required", "默认 Sandbox 未发布"))?;
    compose_execution_recipe(&packaged_harness(provider)?, &sandbox.into_record()?)
}

pub(crate) fn packaged_permission_presets() -> Result<Vec<(String, &'static str)>> {
    let manifest: Value = serde_json::from_str(resource("manifest.json")?).map_err(storage)?;
    let mut files = Vec::new();
    for path in manifest["types"]["permission_profile"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let path = path
            .as_str()
            .ok_or_else(|| err("invalid_template", "权限预设路径无效"))?;
        files.push((path.to_owned(), resource(path)?));
    }
    require(!files.is_empty(), "出厂包缺少权限预设")?;
    Ok(files)
}
