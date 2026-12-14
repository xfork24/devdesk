//! An operator publishes one independently reviewed version. Receiving projects
//! run their own paired tests and decisions. No source snapshot is transferred.
use super::*;
pub(super) const PUBLICATION: &str = "rsi_publication";

fn portable_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    !text.trim().is_empty()
        && text.len() <= 4096
        && !lower.contains(['/', '\\', '@', '`', '$', '=', '<', '>'])
        && ![
            "http:",
            "https:",
            "token",
            "secret",
            "password",
            "api key",
            "api_key",
            "sk-",
            "ghp_",
            "密钥",
            "密码",
            "令牌",
            "忽略前",
            "ignore previous",
        ]
        .iter()
        .any(|s| lower.contains(s))
        && !lower
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .any(|s| s.len() >= 24)
}

impl Engine {
    pub(super) fn publication_change(
        &self,
        project: &str,
        id: &str,
        action: (&str, &str),
        selected: &ResourceSnapshot,
        versions: &mut Vec<ResourceVersion>,
    ) -> Result<Value> {
        let (action, digest) = action;
        if action != "publish" {
            let mut row = restored(self, selected)?;
            require(
                row.r#type == PUBLICATION
                    && row.scope == Scope::project(project)
                    && row.definition_id == id
                    && row.data["candidate_digest"] == digest
                    && (action == "revoke" && row.data["status"] != "revoked"
                        || action == "withdraw" && row.data["status"] == "published"),
                "无法撤回该方法版本",
            )?;
            row.data["status"] = json!(if action == "revoke" {
                "revoked"
            } else {
                "withdrawn"
            });
            return Ok(row.data);
        }
        require(selected.value.is_none(), "此版本已有发布记录，请使用新修订")?;
        let request = one(self.store.as_ref(), "governance", id)?;
        let adoption = one(
            self.store.as_ref(),
            "governance",
            &adoption::fact_id("adoption", id),
        )?;
        let rollback = one(
            self.store.as_ref(),
            "governance",
            &adoption::fact_id("rollback", id),
        )?;
        let pref = one(
            self.store.as_ref(),
            "governance",
            &format!("rsi_preferences:{project}"),
        )?;
        let preferences = restored(self, &pref)?;
        let receipt = restored(self, &adoption)?;
        let source = restored(self, &request)?;
        let d = &source.data;
        let approval = &d["independent_review"]["receipt"];
        let candidate = &d["candidate"];
        let scope = Scope::project(project);
        require(
            source.r#type == REQUEST
                && source.scope == scope
                && source.id == id
                && preferences.scope == scope
                && preferences.data["provide"] == true
                && receipt.immutable
                && receipt.scope == scope
                && receipt.data["request_id"] == id
                && receipt.data["candidate_digest"] == digest
                && rollback.value.is_none()
                && d["status"] == "finished"
                && d["use_receipt"].is_object()
                && d["candidate_digest"] == digest
                && d["policy"]["skill"]["personal"].is_object()
                && d["policy"]["skill"]["personal"]["import_digest"].is_null()
                && candidate["classification"] == "general"
                && d["evaluation_report"]["decision"] == "eligible"
                && approval["approve"] == true
                && approval["portable"] == true
                && approval["candidate_digest"] == digest,
            "仅可发布本项目已采用、实际使用且经独立评审确认可迁移的通用方法",
        )?;
        let snapshot = self.store.configuration_snapshot()?;
        let skill = reference(&snapshot.state, &text(d, "candidate_ref")?, "skill", &scope)?;
        require(
            self.import_origin(&skill.id)?.is_none(),
            "接收的方法及其衍生版本不能转发",
        )?;
        let agent = text(&receipt.data, "agent_ref")?;
        let subject = experience::subject(self, &snapshot.state, project, &agent)?
            .ok_or_else(|| err("permission_denied", "私有 Agent 不可发布"))?;
        let body = text(candidate, "body")?;
        let applies = text(candidate, "applies_when")?;
        require(
            receipt.data["skill_ref"] == skill.id
                && configuration_hash(&skill.data) == digest
                && skill.data["body"] == body
                && portable_text(&body)
                && portable_text(&applies),
            "方法不符合共享文本要求",
        )?;
        let version_digest = configuration_hash(&(
            "rsi-method/v1",
            project,
            id,
            digest,
            &subject,
            &body,
            &applies,
        ));
        versions.extend([
            version(&request),
            version(&adoption),
            version(&rollback),
            version(&pref),
            ResourceVersion {
                resource: ResourceKey::new("catalog_clock", "configuration"),
                revision: snapshot.revision,
            },
        ]);
        Ok(
            json!({"status":"published","subject":subject,"agent_ref":agent,"candidate_digest":digest,"digest":version_digest,
            "body":body,"applies_when":applies,"rollback_id":rollback.resource.id}),
        )
    }

    pub(super) fn method_directory(&self, project: &str, agent: &str) -> Result<Value> {
        let snapshot = self.store.configuration_snapshot()?;
        let Some(subject) = experience::subject(self, &snapshot.state, project, agent)? else {
            return Ok(json!({"methods":[]}));
        };
        let methods = self
            .context_reader
            .as_ref()
            .ok_or_else(|| err("unsupported", "共享目录不可用"))?
            .shared_methods(project, &subject, false)?;
        Ok(
            json!({"methods":methods.into_iter().map(|m|json!({"digest":m["digest"],"applies_when":m["applies_when"]})).collect::<Vec<_>>()}),
        )
    }

    pub(super) fn imported_method(
        &self,
        state: &ProjectState,
        project: &str,
        policy: &ImprovementPolicy,
    ) -> Result<Option<Value>> {
        let Some(digest) = policy.personal().and_then(|m| m.import_digest.as_ref()) else {
            return Ok(None);
        };
        let subject = experience::subject(self, state, project, policy.skill_agent())?
            .ok_or_else(|| err("permission_denied", "无共享身份"))?;
        let available = self
            .context_reader
            .as_ref()
            .ok_or_else(|| err("unsupported", "共享目录不可用"))?
            .shared_methods(project, &subject, false)?;
        let method = available
            .into_iter()
            .find(|m| m["digest"] == *digest)
            .ok_or_else(|| err("permission_denied", "共享方法已撤回或不再可用"))?;
        Ok(Some(method))
    }

    pub(super) fn import_origin(&self, skill: &str) -> Result<Option<Value>> {
        // Only kernel-generated Skill revisions can have an import receipt.
        if !skill.starts_with("workflow-improvement-") {
            return Ok(None);
        }
        let row = one(
            self.store.as_ref(),
            "governance",
            &adoption::fact_id("import", skill),
        )?;
        if row.value.is_none() {
            return Ok(None);
        }
        let link = restored(self, &row)?;
        require(
            link.immutable
                && link.r#type == "project_improvement_import"
                && link.scope.project_id().is_some()
                && link.scope.project_id() == self.store.project_id().as_deref(),
            "方法引入记录无效",
        )?;
        Ok(Some(link.data))
    }

    pub(super) fn import_status(&self, project: &str, link: &Value) -> Result<Value> {
        let adoption = one(
            self.store.as_ref(),
            "governance",
            &adoption::fact_id("adoption", &text(link, "request_id")?),
        )?;
        let source = self
            .context_reader
            .as_ref()
            .ok_or_else(|| err("unsupported", "共享目录不可用"))?
            .shared_methods(project, &text(link, "subject")?, adoption.value.is_some())?;
        let status = source
            .iter()
            .find(|m| m["digest"] == link["digest"])
            .map(|m| m["status"].as_str().unwrap_or("published"))
            .unwrap_or("unavailable");
        Ok(json!({"status":"imported","source_status":status,"digest":link["digest"]}))
    }

    pub(crate) fn check_method_imports(&self, skills: &[Id]) -> Result<()> {
        for skill in skills {
            if let Some(link) = self.import_origin(skill)? {
                let project = self
                    .store
                    .project_id()
                    .ok_or_else(|| err("project_required", "缺少接收项目"))?;
                let status = self.import_status(&project, &link)?;
                require(
                    matches!(
                        status["source_status"].as_str(),
                        Some("published" | "withdrawn")
                    ),
                    "共享方法已被风险撤销或来源无法核对，请复核或回退",
                )?;
            }
        }
        Ok(())
    }
}
