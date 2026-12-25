//! The execution choices a project has made, and the pinned images they need.
use super::*;
use devdesk_core::CatalogStore;
use devdesk_domain::{
    AgentComposition, AgentRuntimeBinding, HarnessDefinition, ProjectState, RuntimeArtifact,
    permission_selection,
};
use std::collections::BTreeMap;

/// One Agent a project would use: the role, the bound revision and what it resolves to.
pub(super) struct Bound {
    pub role: String,
    pub agent: String,
    pub composition: std::result::Result<AgentComposition, String>,
}

/// The configuration a new request of this project starts with.
pub(super) struct Selected {
    pub title: String,
    pub extensions: Vec<String>,
    pub agents: Vec<Bound>,
    worker: bool,
    state: ProjectState,
}

impl Selected {
    pub(super) fn read(workspace: &Workspace, project: &str) -> Result<Self> {
        let packages = workspace.domain_packages()?;
        let engine = workspace.project_engine(Some(project))?;
        let mut state = engine
            .store
            .configuration_snapshot()?
            .state
            .as_ref()
            .clone();
        // A start adopts the enabled package's sources first. This copy, which is
        // never written back, shows the same set.
        if let Some((domain, epoch)) = packages.project_binding(project)? {
            let known: BTreeSet<String> = state.governance.iter().map(|r| r.id.clone()).collect();
            let adopted = packages.domain_sources_at(Some(&domain), epoch)?;
            state
                .governance
                .extend(adopted.into_iter().filter(|r| !known.contains(&r.id)));
        }
        let saved = state
            .governance
            .iter()
            .filter(|r| r.r#type == "project_configuration" && r.definition_id == project)
            .max_by_key(|r| r.version)
            .map(|r| r.data.clone())
            .unwrap_or_default();
        let bindings = match saved["role_agent_bindings"].as_object() {
            Some(saved) if !saved.is_empty() => json!(saved),
            _ => packages
                .project_default(project, "role_agent_bindings")?
                .unwrap_or_default(),
        };
        let agents = bindings
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(role, agent)| {
                let agent = agent.as_str()?;
                let runtime = serde_json::from_value::<AgentRuntimeBinding>(
                    saved["role_runtime_bindings"][role].clone(),
                )
                .ok();
                Some(Bound {
                    role: role.clone(),
                    agent: agent.to_owned(),
                    composition: state
                        .resolve_agent_with_runtime(agent, runtime.as_ref())
                        .map_err(|error| error.message),
                })
            })
            .collect();
        let (extensions, worker) = packages.project_needs(project)?;
        Ok(Self {
            title: workspace
                .global
                .project(project)?
                .map_or_else(|| project.to_owned(), |p| p.title),
            extensions,
            worker,
            agents,
            state,
        })
    }
}

/// Every image the projects name, with who needs it.
#[derive(Default)]
pub(super) struct Pinned {
    images: BTreeMap<String, BTreeSet<String>>,
    unprepared: BTreeMap<String, BTreeSet<String>>,
    unreadable: Vec<String>,
}

impl Pinned {
    pub(super) fn name<'a>(&mut self, images: impl Iterator<Item = &'a Value>, user: &str) {
        for image in images.filter_map(Value::as_str) {
            self.images
                .entry(image.to_owned())
                .or_default()
                .insert(user.to_owned());
        }
    }

    pub(super) fn add(&mut self, workspace: &Workspace, selected: &Selected) -> Result<()> {
        if selected.worker {
            // Every package handler runs in the same pinned base image.
            self.name(
                std::iter::once(&json!(
                    devdesk_adapters::domain_packages::worker::IMAGE_REFERENCE
                )),
                "领域处理器",
            );
        }
        let state = &selected.state;
        let sandbox = match permission_selection(state)
            .and_then(|selection| state.configuration(&selection.sandbox_ref).cloned())
        {
            Ok(sandbox) => sandbox,
            Err(error) => {
                self.unreadable
                    .push(format!("{}：{}", selected.title, error.message));
                return Ok(());
            }
        };
        let harnesses: BTreeSet<&str> = selected
            .agents
            .iter()
            .filter_map(|bound| bound.composition.as_ref().ok())
            .map(|composition| composition.harness_ref.as_str())
            .collect();
        let shared = workspace.global.configuration_snapshot()?.state.clone();
        let installations = workspace.global.runtime_installations()?;
        for harness in harnesses {
            let record = state.configuration(harness)?;
            let definition: HarnessDefinition = record.decode()?;
            let recipe =
                devdesk_adapters::compose_execution_recipe(record, &sandbox)?.recipe_digest();
            // The installation this project froze for the recipe wins; the Host never
            // replaces it by itself.
            let frozen = state
                .governance
                .iter()
                .chain(&shared.governance)
                .find(|r| {
                    r.r#type == "harness_materialization"
                        && r.definition_id == record.id
                        && r.data["recipe_digest"] == recipe
                })
                .and_then(|r| r.data["installation_id"].as_str());
            let installed = installations.iter().rev().find(|i| match frozen {
                Some(id) => i.id == id,
                None => i.recipe_digest.as_deref() == Some(recipe.as_str()),
            });
            let user = format!("{} 的 {}", selected.title, definition.provider);
            match installed.map(|i| &i.artifact) {
                Some(RuntimeArtifact::DockerImage { image_id }) => {
                    self.images
                        .entry(image_id.clone())
                        .or_default()
                        .insert(user);
                }
                _ => {
                    self.unprepared
                        .entry(definition.provider.clone())
                        .or_default()
                        .insert(selected.title.clone());
                }
            }
        }
        Ok(())
    }

    pub(super) fn check(&self, machine: &dyn Machine, docker: bool) -> Vec<Value> {
        let (id, title) = ("images", "固定镜像");
        let join = |users: &BTreeSet<String>| users.iter().cloned().collect::<Vec<_>>().join("、");
        let mut items: Vec<Value> = self
            .unreadable
            .iter()
            .map(|reason| missing(id, title, reason, "在项目设置中选定运行环境权限后重新提交"))
            .collect();
        if !self.unprepared.is_empty() {
            let wanted: Vec<String> = self
                .unprepared
                .iter()
                .map(|(harness, users)| format!("{harness}（{}）", join(users)))
                .collect();
            items.push(missing(
                id,
                title,
                format!("这些 Harness 的执行镜像还没有准备：{}", wanted.join("、")),
                "在设置中为它们准备执行镜像",
            ));
        }
        if !docker {
            items.push(row(
                id,
                title,
                "unchecked",
                format!("Docker 不可用，{} 个镜像无法核对", self.images.len()),
            ));
            return items;
        }
        let absent = self
            .images
            .iter()
            .filter(|(image, _)| !machine.image(image))
            .map(|(image, users)| {
                missing(
                    id,
                    title,
                    format!("本机 Docker 没有 {image}（{}）", join(users)),
                    "用 docker pull 或 docker load 恢复这个镜像，平台不会自动替换已冻结的安装",
                )
            });
        items.extend(absent);
        if items.is_empty() {
            items.push(row(
                id,
                title,
                "passed",
                format!("{} 个都在本机", self.images.len()),
            ));
        }
        items
    }
}
