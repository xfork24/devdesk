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
    if requires("engineering.git/1")
        && let Some(wanted) = params["delivers"]["repository_request"]["repository"].as_str()
    {
        items.push(delivery_repository(
            ctx.store.project_metadata()?.workspace_definition.as_ref(),
            wanted,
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

/// A development project works in one repository. An unconnected one is connected to the
/// prepared repository when it takes the delegation.
fn delivery_repository(workspace: Option<&devdesk_domain::Workspace>, wanted: &str) -> Value {
    let (id, title) = ("delegate.repository", "研发项目的仓库");
    let bound = workspace.map_or("", |workspace| workspace.repository.as_str());
    if bound.is_empty() {
        item(
            id,
            title,
            "passed",
            format!("尚未接入仓库，接单时自动接入 {wanted}"),
            "",
        )
    } else if bound.eq_ignore_ascii_case(wanted) {
        item(id, title, "passed", format!("已接入 {bound}"), "")
    } else {
        item(
            id,
            title,
            "missing",
            format!("已接入 {bound}，不能交付到 {wanted}"),
            "为内部研发服务改绑接入该仓库的项目，或新建一个研发项目后重新授权",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_development_project_of_another_repository_is_found_before_the_request_starts() {
        let workspace = |repository: &str| {
            serde_json::from_value::<devdesk_domain::Workspace>(
                json!({"path":"","repository":repository,"mainline":"main"}),
            )
            .unwrap()
        };
        let status = |bound: Option<&str>| {
            delivery_repository(bound.map(workspace).as_ref(), "owner/new")["status"].clone()
        };
        assert_eq!(status(None), "passed");
        assert_eq!(status(Some("")), "passed");
        assert_eq!(status(Some("Owner/New")), "passed");
        assert_eq!(status(Some("owner/other")), "missing");
    }
}
