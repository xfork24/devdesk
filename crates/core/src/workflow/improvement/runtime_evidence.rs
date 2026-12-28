//! Import an explicitly approved, redacted runtime event page. Runtime records,
//! the source checkpoint, signals, findings and command receipt are one commit.
//! Imported evidence cannot authorize diagnosis, adoption, or deployment.
use super::*;

const EVIDENCE: &str = "runtime_evidence";
const SOURCE: &str = "runtime_source_cursor";

fn digest(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn checked_kind(row: &Value) -> Result<Option<SignalKind>> {
    require(
        row.as_object().is_some_and(|m| m.len() == 6)
            && ["place", "id", "release", "chain"]
                .iter()
                .all(|k| digest(&row[*k]))
            && row["at"]
                .as_u64()
                .is_some_and(|n| n > 0 && n <= i64::MAX as u64),
        "运行证据字段不完整",
    )?;
    Ok(Some(match row["kind"].as_str() {
        Some("completed") => return Ok(None),
        Some("platform_fault") => SignalKind::PlatformFault,
        Some("result_unknown") => SignalKind::ResultUnknown,
        Some("delivery_rejected") => SignalKind::DeliveryRejected,
        Some("step_failed") => SignalKind::StepFailed,
        _ => return Err(err("invalid_params", "未纳入观察的运行事件")),
    }))
}

impl Engine {
    /// The local operator binds the authorized production source and page hash
    /// to this development project. Never take those permissions from the page.
    pub fn import_runtime_evidence(
        &self,
        source: &str,
        approved: &str,
        page: &Value,
    ) -> Result<Value> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "请选择接收项目"))?;
        let prefs = one(
            self.store.as_ref(),
            "governance",
            &format!("rsi_preferences:{project}"),
        )?;
        require(self.observes(&project)?, "当前项目已暂停观察")?;
        let mut body = page.clone();
        let proof = body.as_object_mut().and_then(|o| o.remove("page_digest"));
        require(
            body.as_object()
                .is_some_and(|m| m.len() == 5 && m.contains_key("previous"))
                && digest(&body["source"])
                && body["source"] == source
                && proof == Some(json!(approved))
                && configuration_hash(&body) == approved,
            "运行证据的授权或摘要不匹配",
        )?;
        let items = body["items"]
            .as_array()
            .filter(|v| v.len() <= 64)
            .ok_or_else(|| err("invalid_params", "运行证据超出页长"))?;
        let after = body["after"]
            .as_u64()
            .ok_or_else(|| err("invalid_params", "缺少起始游标"))?;
        let next = after
            .checked_add(items.len() as u64)
            .ok_or_else(|| err("invalid_params", "游标越界"))?;
        require(
            body["next_cursor"].as_u64() == Some(next),
            "运行证据页长与游标不符",
        )?;
        let fp = configuration_hash(&("runtime-evidence/v1", &project, source, approved));
        let command_id = format!("runtime-evidence:{fp}");
        if let Some(saved) = self.store.replay_commit(&command_id, &fp)? {
            return Ok(saved.result);
        }
        let cursor_id = format!("{SOURCE}:{source}");
        let old = one(self.store.as_ref(), "governance", &cursor_id)?;
        let saved = if old.value.is_some() {
            restored(self, &old)?.data
        } else {
            json!({"cursor":0,"chain":null})
        };
        require(
            saved["cursor"].as_u64() == Some(after) && saved["chain"] == body["previous"],
            "运行证据时间线不连续",
        )?;
        if items.is_empty() {
            return Ok(saved);
        }
        let mut pass = Pass {
            reads: vec![version(&prefs), version(&old)],
            changes: vec![],
        };
        let mut seen = BTreeSet::new();
        let mut previous = saved["chain"].clone();
        let mut signals = vec![];
        let mut uses = vec![];
        for item in items {
            let kind = checked_kind(item)?;
            let mut data = item.clone();
            data.as_object_mut()
                .expect("checked object")
                .remove("chain");
            require(
                configuration_hash(&(&previous, &data)) == item["chain"],
                "运行证据链不匹配",
            )?;
            previous = item["chain"].clone();
            let event = item["id"].as_str().expect("checked event");
            // The event ID already includes the originating deployment.
            // One fact can arrive through overlapping admin and role feeds.
            let key = format!("{EVIDENCE}:{event}");
            require(seen.insert(key.clone()), "重复的运行事件")?;
            let place = format!("runtime:{}", item["place"].as_str().expect("checked place"));
            let at = item["at"].as_u64().expect("checked time");
            data["scope"] = json!(source);
            let stored = one(self.store.as_ref(), "governance", &key)?;
            if stored.value.is_some() {
                let mut prior = restored(self, &stored)?.data;
                prior["scope"] = json!(source);
                require(prior == data, "同一运行事件携带冲突证据")?;
                continue;
            }
            self.insert_fact(
                &local(EVIDENCE, &project, key.clone(), "生产运行证据", data, true),
                &mut pass,
            )?;
            if let Some(kind) = kind {
                signals.push(Signal {
                    kind,
                    place,
                    form: kind.meaning().to_string(),
                    evidence: key.clone(),
                    at,
                    instance_id: None,
                    source: Some(ResourceKey::new("governance", key)),
                });
            } else {
                uses.push(Use {
                    place,
                    at,
                    instance_id: None,
                });
            }
        }
        let receipt = json!({"source":source,"cursor":next,"chain":previous,"signals":signals.len(),"uses":uses.len(),"page_digest":approved});
        self.admit_signals(&project, signals, uses, &mut pass)?;
        let mut row = local(
            SOURCE,
            &project,
            cursor_id,
            "生产运行证据游标",
            receipt.clone(),
            false,
        );
        row.revision = old.revision + 1;
        pass.changes.push(ResourceChange {
            resource: old.resource,
            value: self.store.encode_runtime_record(&row)?,
        });
        Ok(self
            .store
            .commit_changes(&PreparedChangeSet {
                command_id,
                fingerprint: fp,
                read_set: ReadSet::new(pass.reads)?,
                changes: pass.changes,
                result: receipt,
                time: now() as i64,
            })?
            .result)
    }
}

// Local, operator-approved handoff. It has no production store, deployment token
// or scheduler access. The recipient reviews the proposed change independently.
impl Engine {
    pub fn propose_runtime_change(
        &self,
        source: &str,
        proposal: &Value,
        approved: &str,
    ) -> Result<Value> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "请选择接收项目"))?;
        let channel = proposal["channel"].as_str().unwrap_or_default();
        let (kind, title) = match channel {
            "agent" => ("skill_revision", "岗位技能修订"),
            "workflow" => ("package_revision", "流程包修订"),
            "platform" => ("delegated_development", "平台受托研发"),
            _ => return Err(err("invalid_params", "未知改进通道")),
        };
        require(
            proposal["project_id"] == project
                && proposal["source"] == source
                && proposal.as_object().is_some_and(|m| m.len() == 8)
                && ["source", "evidence_id", "candidate", "replay_receipt"]
                    .iter()
                    .all(|k| digest(&proposal[*k]))
                && ["operator", "task"].iter().all(|k| {
                    proposal[*k]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty() && s.len() <= 1024)
                })
                && digest(&json!(approved)),
            "改进候选缺少作用域、证据或授权",
        )?;
        let event = proposal["evidence_id"].as_str().expect("checked id");
        let fact = one(
            self.store.as_ref(),
            "governance",
            &format!("{EVIDENCE}:{event}"),
        )?;
        let data = restored(self, &fact)?.data;
        require(
            data["scope"] == source && data["kind"] != "completed" && data["id"] == event,
            "改进依据不属于接收项目和部署",
        )?;
        let fp = configuration_hash(&("runtime-change/v1", &project, approved, proposal));
        let command_id = format!("runtime-change:{fp}");
        if let Some(saved) = self.store.replay_commit(&command_id, &fp)? {
            return Ok(saved.result);
        }
        let result = json!({"kind":kind,"ticket":fp,"baseline":data["release"],"proposal":proposal,
            "decision":"pending_review","authority":"development_only"});
        let mut pass = Pass {
            reads: vec![version(&fact)],
            changes: vec![],
        };
        self.insert_fact(
            &local(
                "runtime_change",
                &project,
                command_id.clone(),
                title,
                result.clone(),
                true,
            ),
            &mut pass,
        )?;
        Ok(self
            .store
            .commit_changes(&PreparedChangeSet {
                command_id,
                fingerprint: fp,
                read_set: ReadSet::new(pass.reads)?,
                changes: pass.changes,
                result,
                time: now() as i64,
            })?
            .result)
    }
}
