//! The SDK's explicit workflow entry is a linked Standard, entity and
//! workflow. A plain catalog, a goal and a package from another authoring
//! format need not supply that entry.
use super::*;

pub(super) fn validate(
    defaults: &Value,
    sources: &[ConfigurationRecord],
    entities: &BTreeMap<String, EntityType>,
    provided: &[ConfigurationRecord],
    manifest: &Manifest,
) -> Result<()> {
    if defaults["authoring"]["generator"] != "devdesk-domain/v1"
        || (defaults.get("workflow_ref").is_none() && defaults.get("standard_ref").is_none())
    {
        return Ok(());
    }
    let workflow = defaults["workflow_ref"]
        .as_str()
        .ok_or_else(|| invalid("模型入口缺少默认工作流 workflow_ref"))?;
    let standard = defaults["standard_ref"]
        .as_str()
        .ok_or_else(|| invalid("模型入口缺少 Standard 引用 standard_ref"))?;
    let source = sources
        .iter()
        .find(|s| s.r#type == "standard" && s.id == standard)
        .ok_or_else(|| invalid(format!("模型入口缺少 Standard 定义 {standard}")))?;
    if !source
        .refs
        .get("root_workflow_refs")
        .and_then(Value::as_array)
        .is_some_and(|roots| roots.iter().any(|r| r == workflow))
    {
        return Err(invalid(format!(
            "Standard {standard} 未声明根工作流 {workflow}"
        )));
    }
    let workflow_source = sources
        .iter()
        .find(|s| s.r#type == "workflow" && s.id == workflow)
        .ok_or_else(|| invalid(format!("模型入口缺少工作流定义 {workflow}")))?;
    let mut owners = entities
        .iter()
        .filter_map(|(name, entity)| {
            entity
                .workflows
                .get(workflow)
                .map(|binding| (name, binding))
        })
        .peekable();
    if owners.peek().is_none() {
        return Err(invalid(format!(
            "模型入口工作流 {workflow} 缺少工作对象绑定"
        )));
    }
    for (name, binding) in owners {
        if workflow_source.data["inputs"].get(&binding.input).is_none() {
            return Err(invalid(format!(
                "工作对象 {name} 绑定的工作流 {workflow} 缺少输入 {}",
                binding.input
            )));
        }
    }

    // Only typed references are dependencies. A platform tool named in
    // examples, source evidence or a literal argument grants no capability.
    let handlers: BTreeMap<_, _> = provided
        .iter()
        .chain(sources)
        .filter(|s| s.r#type == "tool" && s.data["implementation"] == "platform")
        .filter_map(|s| Some((s.id.as_str(), s.data["qualified_name"].as_str()?)))
        .collect();
    for source in sources {
        for edge in configuration_edges(source)? {
            if edge.expected_type == "tool"
                && let Some(handler) = handlers.get(edge.to.as_str())
                && !manifest
                    .requires
                    .handlers
                    .iter()
                    .any(|name| name == handler)
            {
                return Err(invalid(format!(
                    "{} 采用工具 {}，requires.handlers 缺少 {handler}",
                    source.id, edge.to
                )));
            }
        }
    }
    Ok(())
}
