//! Explicit ownership facts shared by material and conversation use cases.
use crate::{concurrency::*, *};

pub(crate) struct WorkOwnerFacts {
    pub id: Id,
    pub owner: ResourceSnapshot,
    pub project: Id,
    pub material: MaterialOwner,
    pub scope: Scope,
    pub read_set: ReadSet,
    pub parent: Option<ResourceSnapshot>,
}
impl WorkOwnerFacts {
    pub fn read(store: &dyn EngineeringStore, id: &str) -> Result<Self> {
        let mut keys = vec![ResourceKey::new("project", id)];
        if let Some(project) = store.project_id() {
            keys.push(ResourceKey::new(
                "governance",
                domain_entity_key(&project, id),
            ));
        }
        let rows = store.read_resources(&keys)?;
        require(
            rows.len() == keys.len() && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
            "工作归属事实读取不完整",
        )?;
        let present = rows
            .iter()
            .filter(|r| r.value.is_some())
            .collect::<Vec<_>>();
        require(present.len() == 1, "工作对象不存在或身份有歧义")?;
        let owner = (*present[0]).clone();
        let raw = owner.value.as_ref().unwrap();
        let mut guards = rows
            .iter()
            .map(|r| ResourceVersion {
                resource: r.resource.clone(),
                revision: r.revision,
            })
            .collect::<Vec<_>>();
        let (project, material, scope, parent) = match owner.resource.kind.as_str() {
            "project" => (
                id.to_owned(),
                MaterialOwner::Project { id: id.into() },
                Scope::project(id),
                None,
            ),
            "governance" => {
                let project = store
                    .project_id()
                    .ok_or_else(|| err("invalid_scope", "领域对象需要项目库"))?;
                require(
                    crate::domain_entities::live_entity_record(raw)
                        && serde_json::from_value::<Scope>(raw["scope"].clone())
                            .is_ok_and(|scope| scope == Scope::project(&project)),
                    "领域对象不属于此项目",
                )?;
                (
                    project.clone(),
                    MaterialOwner::Project {
                        id: project.clone(),
                    },
                    Scope::project(&project),
                    None,
                )
            }
            _ => return Err(err("invalid_scope", "无效工作归属")),
        };
        require(
            store.project_id().is_none_or(|id| id == project),
            "工作对象不属于当前项目库",
        )?;
        let live_key = ResourceKey::new("project_live", &project);
        let live = store
            .read_resources(std::slice::from_ref(&live_key))?
            .into_iter()
            .next()
            .ok_or_else(|| err("storage", "项目运行模式读取不完整"))?;
        require(live.revision == 1, "历史项目只读")?;
        guards.push(ResourceVersion {
            resource: live_key,
            revision: live.revision,
        });
        Ok(Self {
            id: id.into(),
            owner,
            project,
            material,
            scope,
            read_set: ReadSet::new(guards)?,
            parent,
        })
    }
    pub fn require_revision(&self, expected: Option<u64>) -> Result<()> {
        if expected == Some(self.owner.revision) {
            Ok(())
        } else {
            Err(err(
                "revision_conflict",
                "工作原版本已改变，请保留草稿并刷新",
            ))
        }
    }
    pub fn require_editable(&self) -> Result<()> {
        require(
            self.owner
                .value
                .as_ref()
                .is_some_and(|v| v["status"] != "completed")
                && self
                    .parent
                    .as_ref()
                    .is_none_or(|p| p.value.as_ref().is_some_and(|v| v["status"] != "completed")),
            "已完成工作已冻结",
        )
    }
    pub fn advance(&self) -> Result<ResourceChange> {
        require(
            self.owner.resource.kind != "governance",
            "领域对象修订需要领域对象命令",
        )?;
        let mut value = self
            .owner
            .value
            .clone()
            .ok_or_else(|| err("not_found", "原工作对象缺失"))?;
        value["revision"] = json!(self.owner.revision + 1);
        Ok(ResourceChange {
            resource: self.owner.resource.clone(),
            value,
        })
    }

    pub fn work_reference(&self) -> WorkReference {
        match self.owner.resource.kind.as_str() {
            "project" => WorkReference::Project {
                id: self.id.clone(),
            },
            _ => WorkReference::Entity {
                id: self.id.clone(),
                project: self.project.clone(),
            },
        }
    }
}

impl Engine {
    pub(crate) fn material_input_witnesses(&self, project: &str, ids: &[Id]) -> Result<ReadSet> {
        require(ids.len() <= 256, "材料输入引用超出预算")?;
        let mut keys = Vec::new();
        let mut unique = std::collections::BTreeSet::new();
        for id in ids {
            require(unique.insert(id), "材料输入引用重复")?;
            keys.push(ResourceKey::new("document_ownership", id));
            keys.push(ResourceKey::new("workflow_output_scope", id));
        }
        let rows = self.store.read_resources(&keys)?;
        require(
            rows.len() == keys.len() && rows.iter().zip(&keys).all(|(r, k)| &r.resource == k),
            "材料输入来源读取不完整",
        )?;
        let mut guards = Vec::new();
        for pair in rows.as_chunks::<2>().0 {
            let valid = pair[0]
                .value
                .as_ref()
                .is_some_and(|doc| doc["project_id"] == project)
                || pair[1].value.as_ref().is_some_and(|r| {
                    serde_json::from_value::<Scope>(r["scope"].clone())
                        .is_ok_and(|s| s.project_id() == Some(project))
                });
            require(valid, "材料输入必须属于同一项目")?;
            guards.extend(pair.iter().map(|r| ResourceVersion {
                resource: r.resource.clone(),
                revision: r.revision,
            }));
        }
        ReadSet::default().merge(guards)
    }
}
