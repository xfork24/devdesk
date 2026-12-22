//! The engineering part of the pre-flight a Host runs before it accepts a request.
//! The Host calls it once per project that will take part, with that project's
//! store, and adds the returned rows to its own.
use super::*;
use devdesk_core::handler_registry::registered_group_for_resource;
use github::preflight::item;

pub(super) const QUESTION: &str = "extension.preflight";

/// `extensions`: the extension groups the project's package requires.
/// `request`: the submitted form, only for the project that receives it.
/// Returns `items` and the pinned `images` the project's saved tests name.
pub(super) fn run(ctx: &ExtensionContext<'_>, root: &Path, params: &Value) -> Result<Value> {
    let requires = |group: &str| {
        params["extensions"]
            .as_array()
            .is_some_and(|groups| groups.iter().any(|g| g == group))
    };
    let mut items = Vec::new();
    if params["request"].is_object() && requires("engineering.git/1") {
        items.extend(github::preflight::check(
            &github::GitHubPullRequests::new(root)?,
            params["request"].get("repository_request"),
        ));
    }
    let mut images = Vec::new();
    if let (Some(group), Some(domain), Some(project)) = (
        registered_group_for_resource("reporters"),
        ctx.domain_reader,
        ctx.project_id,
    ) && requires(&group)
    {
        let state = ctx.store.configuration_snapshot()?.state.clone();
        let tests = state
            .governance
            .iter()
            .filter(|r| r.r#type == "project_configuration" && r.definition_id == project)
            .max_by_key(|r| r.version)
            .map(|r| r.data["test_configuration"].clone())
            .unwrap_or_default();
        if let Some(image) = tests["regression"]["image"]
            .as_str()
            .filter(|image| !image.is_empty())
        {
            images.push(json!(image));
        }
        let mut runners = vec![
            tests["independent_runner"].as_str().unwrap_or("node_test"),
            tests["regression"]["runner"]
                .as_str()
                .unwrap_or("node_test"),
        ];
        runners.dedup();
        for runner in runners {
            let found = domain.resource(project, &group, "reporters", runner)?;
            items.push(match found {
                Some((digest, _)) => item(
                    "tests.reporter",
                    "测试报告器",
                    "passed",
                    format!("{runner} · {}", &digest[..12.min(digest.len())]),
                    "",
                ),
                None => item(
                    "tests.reporter",
                    "测试报告器",
                    "missing",
                    format!("领域包没有提供 {runner} 的报告器"),
                    "安装并启用随本版本提供的领域包",
                ),
            });
        }
    }
    Ok(json!({"items":items,"images":images}))
}
