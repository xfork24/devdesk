//! A source is immutable. The per-cause cursor carries no execution authority.
use super::*;
use matching::Group;

const SOURCE: &str = "workflow_improvement_source";
const CAUSE: &str = "workflow_improvement_cause";
const DISCUSSION: &str = "workflow_improvement_feedback";

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Feedback {
    requests: Vec<Id>,
    sources: Vec<Id>,
}
impl Feedback {
    pub(crate) fn add_to(&self, response: &mut Value) {
        if let Some(first) = self.requests.first() {
            response["workflow_improvement_id"] = json!(first);
        }
        response["workflow_improvement_ids"] = json!(self.requests);
        response["workflow_improvement_sources"] = json!(self.sources);
    }
}

#[derive(Default)]
pub(crate) struct Admission {
    pub(crate) reads: ReadSet,
    pub(crate) changes: Vec<ResourceChange>,
    pub(crate) response: Feedback,
}

impl Admission {
    pub(super) fn new(reads: ReadSet) -> Self {
        Self {
            reads,
            ..Self::default()
        }
    }
    fn insert(
        &mut self,
        engine: &Engine,
        project: &str,
        kind: &str,
        id: Id,
        data: Value,
    ) -> Result<()> {
        let mut row = record(
            kind,
            project.into(),
            Scope::project(project),
            "改进触发".into(),
            1,
            None,
            data,
            true,
        );
        row.id = id;
        let resource = ResourceKey::new("governance", &row.id);
        self.reads = self.reads.merge([ResourceVersion {
            resource: resource.clone(),
            revision: 0,
        }])?;
        self.changes.push(ResourceChange {
            resource,
            value: engine.store.encode_runtime_record(&row)?,
        });
        Ok(())
    }
    pub(super) fn feedback(&mut self, engine: &Engine, project: &str, turn: &str) -> Result<()> {
        self.insert(
            engine,
            project,
            DISCUSSION,
            format!("{DISCUSSION}:{turn}"),
            json!(self.response),
        )
    }

    pub(super) fn observe(
        &mut self,
        engine: &Engine,
        project: &str,
        group: Group<'_>,
        origin: Value,
    ) -> Result<()> {
        let asset = &group.detail["asset_key"];
        let failure = &origin["failure"];
        let (id, event, cause) = if origin["kind"] == "discussion" {
            let mut refs = origin["experience"]
                .as_array()
                .ok_or_else(|| err("invalid_params", "改进反馈缺少经验快照"))?
                .iter()
                .map(|v| text(&v["reference"], "snapshot_id"))
                .collect::<Result<Vec<_>>>()?;
            refs.sort();
            refs.dedup();
            let turn = text(&origin, "turn_id")?;
            (
                turn.clone(),
                json!([turn, refs]),
                json!(["discussion", refs]),
            )
        } else {
            let step = text(&origin, "execution_id")?;
            (
                step.clone(),
                json!([step, failure["source_ref"]]),
                json!([
                    origin["workflow_ref"],
                    origin["step"],
                    failure["kind"],
                    failure["code"]
                ]),
            )
        };
        // A policy update cannot turn a previously consumed event into fresh authority.
        let key = configuration_hash(&(project, asset, &origin["kind"], event));
        let source = format!("{SOURCE}:{key}");
        let seen = one(engine.store.as_ref(), "governance", &source)?;
        if seen.value.is_some() {
            return Ok(());
        }
        self.response.sources.push(source.clone());
        let mut evidence = json!({"origin":origin,"match":group.detail,"dedup_key":key,"status":"decision_required"});
        if let Some(policy) = group.selected {
            let rule = &policy.1.matching;
            let cause_id = format!(
                "{CAUSE}:{}",
                configuration_hash(&(
                    project,
                    asset,
                    cause,
                    &policy.1.policy_id,
                    policy.0.revision
                ))
            );
            let saved = one(engine.store.as_ref(), "governance", &cause_id)?;
            self.reads = self.reads.merge([version(&saved)])?;
            let mut cursor = if saved.value.is_some() {
                let row = restored(engine, &saved)?;
                require(
                    row.r#type == CAUSE && row.scope == Scope::project(project),
                    "触发分组不属于当前项目",
                )?;
                row
            } else {
                let mut row = record(
                    CAUSE,
                    project.into(),
                    Scope::project(project),
                    "改进根因".into(),
                    1,
                    None,
                    Value::Null,
                    false,
                );
                row.id = cause_id.clone();
                row
            };
            let at = now();
            let mut current = None;
            if let Some(existing) = cursor.data["request_id"].as_str() {
                let row = one(engine.store.as_ref(), "governance", existing)?;
                self.reads = self.reads.merge([version(&row)])?;
                if row.value.is_some() {
                    let request = restored(engine, &row)?;
                    require(
                        request.r#type == REQUEST
                            && request.scope == cursor.scope
                            && request.data["cause_id"] == cause_id,
                        "来源与请求不一致",
                    )?;
                    if request.data["lifecycle"]["archivable"] == false {
                        current = Some(existing.to_owned());
                    }
                }
            }
            let mut count = cursor.data["pending"].as_u64().unwrap_or(0);
            let mut until = cursor.data["cooldown_until"].as_u64().unwrap_or(0);
            let status = if current.is_some() {
                "attached"
            } else {
                count += 1;
                if count < u64::from(rule.threshold) {
                    "collecting"
                } else if at < until {
                    "cooldown"
                } else {
                    // Preserve the public legacy receipt for the unnamed policy.
                    let identity = if matching::is_default(&policy.1.policy_id)
                        && one(
                            engine.store.as_ref(),
                            "governance",
                            &format!("{REQUEST}:{id}"),
                        )?
                        .value
                        .is_none()
                    {
                        &id
                    } else {
                        &key
                    };
                    let (change, guards) = engine
                        .improvement_request(policy, identity, &origin, &source, &cause_id)?;
                    self.reads = self.reads.merge(guards)?;
                    current = Some(change.resource.id.clone());
                    self.changes.push(change);
                    count = 0;
                    until = at.saturating_add(rule.cooldown_ms);
                    "registered"
                }
            };
            evidence["status"] = json!(status);
            evidence["request_id"] = json!(current);
            evidence["cause_id"] = json!(cause_id);
            evidence["previous"] = cursor.data["latest"].clone();
            if let Some(request) = &current {
                self.response.requests.push(request.clone());
            }
            let data = json!({"request_id":current,"latest":source,"pending":count,"cooldown_until":until});
            update_record(&mut cursor, data);
            cursor.revision = saved.revision + 1;
            self.changes.push(ResourceChange {
                resource: saved.resource,
                value: engine.store.encode_runtime_record(&cursor)?,
            });
        }
        self.insert(engine, project, SOURCE, source, evidence)
    }
}
impl Engine {
    pub(crate) fn feedback_receipt(&self, project: &str, turn: &str) -> Result<Option<Feedback>> {
        let row = one(
            self.store.as_ref(),
            "governance",
            &format!("{DISCUSSION}:{turn}"),
        )?;
        if row.value.is_none() {
            return Ok(None);
        }
        let record = restored(self, &row)?;
        require(
            record.r#type == DISCUSSION && record.scope == Scope::project(project),
            "改进反馈不属于当前项目",
        )?;
        record.decode().map(Some)
    }

    pub(super) fn source_view(&self, project: &str, params: &Value) -> Result<Value> {
        let get = |key: &str, kind: &str| -> Result<Value> {
            let row = restored(self, &one(self.store.as_ref(), "governance", key)?)?;
            require(
                row.r#type == kind && row.scope == Scope::project(project),
                "改进记录不属于当前项目",
            )?;
            Ok(row.data)
        };
        let after = params["after"].as_str();
        if params["view"] == "decisions" {
            let page = self
                .store
                .runtime_record_page(SOURCE, "decision_required", after)?;
            let mut items = vec![];
            for id in page.ids {
                items.push(json!({"id":id,"data":get(&id,SOURCE)?}));
            }
            return Ok(json!({"items":items,"next_after":page.next_after}));
        }
        if params["view"] == "source" {
            return get(&text(params, "id")?, SOURCE);
        }
        let request = get(&text(params, "id")?, REQUEST)?;
        let cause = text(&request, "cause_id")?;
        let mut next = match after {
            Some(key) => {
                let row = get(key, SOURCE)?;
                require(row["cause_id"] == cause, "游标与请求不一致")?;
                row["previous"].clone()
            }
            None => get(&cause, CAUSE)?["latest"].clone(),
        };
        let mut items = vec![];
        let limit = params["limit"].as_u64().unwrap_or(10).clamp(1, 16) as usize;
        while let Some(key) = next.as_str() {
            let mut data = get(key, SOURCE)?;
            require(data["cause_id"] == cause, "来源与请求不一致")?;
            data["id"] = json!(key);
            next = data["previous"].clone();
            items.push(data);
            if items.len() >= limit {
                break;
            }
        }
        let cursor = (!next.is_null()).then(|| items.last().unwrap()["id"].clone());
        Ok(json!({"cause_id":cause,"items":items,"next_after":cursor}))
    }
}
