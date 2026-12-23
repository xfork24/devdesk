//! Whether the project that would do the delegated part takes work from this one.
//! Without that the request stops right after its requirements are signed.
use super::*;

const ID: &str = "delegate.entry";
const TITLE: &str = "研发受托入口";

/// The projects that could take the work of `entry` from this one, with the state
/// of their entry. A project never delegates to itself.
pub(super) fn projects(
    workspace: &Workspace,
    request: &Request<'_>,
    entry: &str,
) -> Result<Vec<Value>> {
    let packages = workspace.domain_packages()?;
    Ok(
        release::lifecycle::entry_candidates(workspace, packages, request.project, entry)
            .into_iter()
            .filter(|project| project["id"] != request.project)
            .collect(),
    )
}

/// `bound`: the projects the development services are already bound to. Without a
/// binding the only possible project counts, and with several the submitter chooses.
pub(super) fn check(
    workspace: &Workspace,
    request: &Request<'_>,
    entry: &str,
    bound: &BTreeSet<String>,
    projects: &[Value],
) -> Result<Vec<Value>> {
    if workspace
        .domain_packages()?
        .delegation_provider(entry)?
        .is_none()
    {
        // `delegate.project` names the missing package.
        return Ok(Vec::new());
    }
    let chosen: Vec<&Value> = projects
        .iter()
        .filter(|project| {
            project["id"].as_str().is_some_and(|id| bound.contains(id))
                || (bound.is_empty() && projects.len() == 1)
        })
        .collect();
    if chosen.is_empty() {
        let detail = match projects.len() {
            0 => "没有别的项目可以承接研发委托".to_owned(),
            count => format!("有 {count} 个项目可以承接，还没有选定"),
        };
        return Ok(vec![gap(request, entry, &detail, None, projects)]);
    }
    Ok(chosen
        .into_iter()
        .map(|project| {
            let title = project["title"].as_str().unwrap_or_default();
            let mut item = if project["entry_ready"] == true {
                row(ID, TITLE, "passed", format!("{title} 已向本项目开放"))
            } else if let Some(conflict) = project["entry_conflict"].as_object() {
                conflicting(request, entry, project, conflict, projects)
            } else {
                let detail = format!("{title} 还没有向本项目开放 {entry}");
                gap(request, entry, &detail, project["id"].as_str(), projects)
            };
            item["project"] = json!(title);
            item
        })
        .collect())
}

/// The entry names another workflow than the project starts, so it would refuse the work.
/// Publishing it again settles that only when the selected workflow can do such work.
fn conflicting(
    request: &Request<'_>,
    entry: &str,
    project: &Value,
    conflict: &serde_json::Map<String, Value>,
    projects: &[Value],
) -> Value {
    let name = |key: &str| conflict[key].as_str().unwrap_or_default();
    let title = project["title"].as_str().unwrap_or_default();
    let detail = format!(
        "{title} 选用的工作流是 {}，与入口的 {} 不一致，接单会被拒绝",
        name("selected"),
        name("entry")
    );
    if conflict["renewable"] == true {
        return gap(request, entry, &detail, project["id"].as_str(), projects);
    }
    let fix = format!("在该项目的设置中改选 {}", name("entry"));
    missing(ID, TITLE, detail, &fix)
}

fn gap(
    request: &Request<'_>,
    entry: &str,
    detail: &str,
    target: Option<&str>,
    projects: &[Value],
) -> Value {
    let mut item = if attended(request) {
        deferred(
            ID,
            TITLE,
            detail,
            "研发授权时由人选定承接项目，并一并开放入口",
        )
    } else {
        missing(
            ID,
            TITLE,
            detail,
            "在申请页选定研发项目并一次授权，或由操作员在该项目开放入口（workflow.delegation.publish），来源包含本项目",
        )
    };
    item["action"] = json!({"kind":"workflow.delegation.publish","entry":entry,
        "source_project_id":request.project,"target_project_id":target,"projects":projects});
    item
}
