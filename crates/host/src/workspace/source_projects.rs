//! Which project holds the source a finding has to be repaired in.
//!
//! The platform names its own repository, a package names the one it is built from. The
//! project connected to that repository is looked up, never guessed. Knowing it grants
//! nothing: the first hand-over still saves the receiving policy an operator confirms.
use super::*;

const PLATFORM: &str = env!("CARGO_PKG_REPOSITORY");

/// `owner/name` of an address, however it was written down.
fn short_name(address: &str) -> &str {
    let path = address
        .trim()
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let mut parts = path.rmatch_indices(['/', ':']);
    parts.next();
    parts.next().map_or(path, |(at, _)| &path[at + 1..])
}
fn repository_name(address: &str) -> String {
    short_name(address).to_ascii_lowercase()
}

fn connected(project: &Project, wanted: &str) -> bool {
    let kept = project.workspace_definition.as_ref();
    let planned = project.connection.as_ref();
    [
        kept.map(|workspace| workspace.repository.as_str()),
        planned.and_then(|connection| connection["repository"].as_str()),
    ]
    .into_iter()
    .flatten()
    .any(|name| repository_name(name) == wanted)
}

/// The one project connected to the repository, or why there is none to name.
fn located(repository: &str, projects: &[Project]) -> Value {
    let name = short_name(repository);
    let wanted = repository_name(repository);
    let found: Vec<_> = projects.iter().filter(|p| connected(p, &wanted)).collect();
    match found.as_slice() {
        [project] => json!({"repository":name,"project_id":project.id,"title":project.title}),
        [] => json!({"repository":name,
            "reason":format!("没有项目连接 {name}，请先创建项目并连接这个仓库")}),
        many => {
            let titles: Vec<_> = many.iter().map(|p| p.title.as_str()).collect();
            json!({"repository":name,"reason":format!(
                "有 {} 个项目都连接了 {name}：{}。平台不替您选，请只保留一个连接",
                many.len(), titles.join("、"))})
        }
    }
}

impl Workspace {
    /// Where platform and process findings of one project are repaired.
    pub(super) fn source_projects(
        &self,
        project: &str,
        origin: RequestOrigin<'_>,
    ) -> Result<Value> {
        // The answer names projects of other packages.
        require(
            !matches!(
                origin,
                RequestOrigin::DomainFrame(_) | RequestOrigin::Client
            ),
            "只有操作员能查看源码项目",
        )?;
        self.located_sources(project)
    }

    /// Whether findings of the category are repaired in this very project.
    pub(crate) fn check_source_project(&self, project: &str, category: &str) -> Result<()> {
        let source = &self.located_sources(project)?[category];
        match source["project_id"].as_str() {
            Some(id) if id == project => Ok(()),
            Some(_) => Err(err(
                "configuration_required",
                format!(
                    "这类问题的源码在项目 {} 里，不在本项目自动立项，请转交",
                    source["title"].as_str().unwrap_or_default()
                ),
            )),
            None => Err(err(
                "configuration_required",
                source["reason"].as_str().unwrap_or("找不到源码项目"),
            )),
        }
    }

    /// Carries findings to the project that holds their source and the outcome back. It acts
    /// only under the standing grant an operator gave in the receiving project.
    pub(super) fn carry_findings(&self, engine: &Engine) -> Result<()> {
        let Some(project) = engine.store.project_id() else {
            return Ok(());
        };
        let target = |id: &str| match self.project_engine(Some(id)) {
            Ok(engine) => Ok(Some(engine)),
            // Removed, or not opened yet.
            Err(error) if error.code == "not_found" => Ok(None),
            Err(error) => Err(error),
        };
        let sources = std::cell::OnceCell::new();
        let holder = |category: &str| -> Result<Option<Arc<Engine>>> {
            if sources.get().is_none() {
                let _ = sources.set(self.located_sources(&project)?);
            }
            match sources
                .get()
                .and_then(|found: &Value| found[category]["project_id"].as_str())
            {
                // Its own findings are routed inside the project, see routing.rs.
                Some(id) if id != project => target(id),
                _ => Ok(None),
            }
        };
        let offers = engine.outgoing_findings(&|category| {
            holder(category)?.map_or(Ok(None), |source| source.takes_findings_since())
        })?;
        for offer in offers {
            if let Some(source) = holder(offer["category"].as_str().unwrap_or_default())?
                && let Some(receipt) = source.take_finding(&offer)?
            {
                engine.finding_taken(&offer, &receipt)?;
            }
        }
        engine.follow_handed_over(&|project, request| {
            target(project)?.map_or(Ok(None), |source| source.finding_outcome(request))
        })
    }

    fn located_sources(&self, project: &str) -> Result<Value> {
        let mut projects = vec![];
        loop {
            let (page, total) = self
                .global
                .projects_visible(projects.len(), 100, false, None)?;
            let more = !page.is_empty();
            projects.extend(page);
            if !more || projects.len() >= total {
                break;
            }
        }
        let process = match self.domain_packages()?.project_repository(project) {
            Ok(Some(repository)) => located(&repository, &projects),
            Ok(None) => json!({"reason":"本项目所属的包没有声明源码仓库，流程问题暂时不能转交"}),
            Err(error) if error.retryable_conflict() => return Err(error),
            Err(error) => json!({"reason":error.message}),
        };
        Ok(json!({"platform":located(PLATFORM, &projects),"process":process}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str, workspace: &str, connection: Value) -> Project {
        serde_json::from_value(
            json!({"id":id,"title":format!("项目 {id}"),"workspace":"unused",
            "workspace_definition":(!workspace.is_empty()).then(|| json!({
                "repository":workspace,"mainline":"main","path":""})),
            "connection":connection,"execution_mode":"live","concurrency":1,"revision":1}),
        )
        .unwrap()
    }

    #[test]
    fn the_only_connected_project_is_named_however_the_repository_is_written() {
        for (workspace, connection) in [
            ("Owner/Source", Value::Null),
            ("git@github.com:owner/source.git", Value::Null),
            ("", json!({"repository":"https://github.com/owner/source/"})),
        ] {
            let all = [
                project("other", "owner/source-2", Value::Null),
                project("bare", "", Value::Null),
                project("p", workspace, connection),
            ];
            assert_eq!(
                located("owner/source", &all),
                json!({"repository":"owner/source","project_id":"p","title":"项目 p"})
            );
        }
    }

    #[test]
    fn no_project_or_several_give_a_reason_and_never_a_choice() {
        let none = located("owner/source", &[]);
        assert!(none["project_id"].is_null());
        assert!(none["reason"].as_str().unwrap().contains("没有项目连接"));
        let several = [
            project("a", "owner/source", Value::Null),
            project("b", "owner/source", Value::Null),
        ];
        let several = located("owner/source", &several);
        assert!(several["project_id"].is_null());
        let reason = several["reason"].as_str().unwrap();
        assert!(reason.contains("项目 a、项目 b"), "{reason}");
    }

    #[test]
    fn a_project_without_a_declaring_package_still_reaches_the_platform_source() {
        let root = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::open_with_adapters(root.path(), crate::test_runtime::adapters()).unwrap();
        let id = super::super::tests::create(&workspace, "业务项目");
        let read = || {
            workspace
                .dispatch(
                    "query.workflow_improvement",
                    json!({"project_id":id,"view":"source_projects"}),
                )
                .unwrap()
        };
        let view = read();
        assert_eq!(view["platform"]["repository"], "xfork24/devdesk");
        assert!(view["platform"]["project_id"].is_null());
        assert!(
            view["process"]["reason"]
                .as_str()
                .unwrap()
                .contains("没有声明")
        );
        let refused = workspace.source_projects(&id, RequestOrigin::Client);
        assert!(refused.is_err());
    }
}
