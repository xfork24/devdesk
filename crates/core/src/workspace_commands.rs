//! Workspace metadata edits admitted from explicit native facts.
use crate::{
    concurrency::*, platform_facts::one, work_owners::WorkOwnerFacts,
    workflow_commits::WorkflowCommit, *,
};

impl Engine {
    pub(crate) fn native_workspace_command(
        &self,
        method: &str,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Option<Value>> {
        if method != "project.update" {
            return Ok(None);
        }
        require(
            matches!(context.actor(), WorkflowActor::Human),
            "项目编辑需要实际 Human 来源",
        )?;
        if let Some(receipt) = self.store.replay_commit(&c.command_id, fingerprint)? {
            return Ok(Some(receipt.result));
        }
        require(c.payload.get("scenario").is_none(), "不再支持模拟场景参数")?;
        let project = c
            .target
            .clone()
            .ok_or_else(|| err("invalid_params", "缺少 Project"))?;
        let owner = WorkOwnerFacts::read(self.store.as_ref(), &project)?;
        require(owner.owner.resource.kind == "project", "需要 Project 归属")?;
        context.require_project(&project)?;
        let mut commit = WorkflowCommit::new(self, method, c, context)?;
        commit.witness(owner.read_set.versions().iter().cloned())?;
        owner.require_revision(c.expected_revision)?;
        require(
            c.payload.as_object().is_some_and(|fields| {
                fields.keys().all(|key| {
                    ["title", "workspace", "concurrency", "workspace_definition"]
                        .contains(&key.as_str())
                })
            }),
            "Project 更新包含未知字段",
        )?;
        let mut next: Project = serde_json::from_value(owner.owner.value.clone().unwrap())
            .map_err(|e| err("storage", e.to_string()))?;
        if c.payload.get("title").is_some() {
            next.title = text(&c.payload, "title")?;
        }
        if let Some(value) = c.payload.get("concurrency") {
            let value = value
                .as_u64()
                .filter(|v| (1..=32).contains(v))
                .ok_or_else(|| err("invalid_params", "并发额度需为 1 至 32"))?;
            next.concurrency = value as u32;
        }
        if let Some(value) = c.payload.get("workspace_definition") {
            let workspace: Workspace = serde_json::from_value(value.clone())
                .map_err(|e| err("invalid_params", e.to_string()))?;
            require(!workspace.mainline.trim().is_empty(), "mainline 不可为空")?;
            next.workspace = workspace.path.clone();
            next.workspace_definition = Some(workspace);
        } else if c.payload.get("workspace").is_some() {
            next.workspace = text(&c.payload, "workspace")?;
            if let Some(workspace) = &mut next.workspace_definition {
                workspace.path = next.workspace.clone();
            }
        }
        let binding = one(self.store.as_ref(), "repository_project_state", &project)?;
        let actual: Project = serde_json::from_value(owner.owner.value.clone().unwrap())
            .map_err(|e| err("storage", e.to_string()))?;
        if binding
            .value
            .as_ref()
            .is_some_and(|v| v["worktree_exists"] == true)
        {
            require(
                next.workspace == actual.workspace
                    && json!(next.workspace_definition) == json!(actual.workspace_definition),
                "已有仓库工作副本的项目不能原地切换绑定",
            )?;
        }
        commit.witness([crate::workflow_resources::version(&binding)])?;
        next.revision += 1;
        commit.change(ResourceChange {
            resource: owner.owner.resource.clone(),
            value: json!(next),
        })?;
        commit
            .finish(fingerprint, json!({"id":project,"revision":next.revision}))
            .map(Some)
    }
}
