//! Packaged core factory resources are an adapter concern; application validation remains in core.
use super::*;
include!(concat!(env!("OUT_DIR"), "/template_files.rs"));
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
    devdesk_core::handler_registry::ensure_kernel();
    devdesk_core::install_driver_capabilities(harness::driver_capability_registry())?;
    static READY: std::sync::OnceLock<Result<()>> = std::sync::OnceLock::new();
    READY
        .get_or_init(|| {
            let bundle = read_bundle(resource)?;
            devdesk_core::install_configuration_bundle(bundle)
        })
        .clone()
}

pub(crate) fn read_bundle<'a>(
    resource: impl Fn(&str) -> Result<&'a str>,
) -> Result<devdesk_core::ConfigurationBundle> {
    devdesk_core::read_configuration_bundle(resource)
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
    packaged_runtime_in(provider, sandbox)
}
/// The same harness in a sandbox that an extension ships.
pub fn packaged_runtime_in(
    provider: HarnessProvider,
    sandbox: SourceDefinition,
) -> Result<ExecutionRecipe> {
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
