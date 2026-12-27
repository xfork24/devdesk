//! A source is immutable. The per-cause cursor carries no execution authority.
use super::*;
use matching::Group;

pub(super) const SOURCE: &str = "workflow_improvement_source";
const CAUSE: &str = "workflow_improvement_cause";
const DISCUSSION: &str = "workflow_improvement_feedback";

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Feedback {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) handoff: Option<ImprovementAsset>,
    pub(super) requests: Vec<Id>,
    pub(super) sources: Vec<Id>,
}
impl Feedback {
    pub(crate) fn add_to(&self, response: &mut Value) {
        if let Some(asset) = self.handoff {
            response["improvement_handoff"] = json!(asset);
        }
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
    // The observer sees this claim in the very same commit as the failed execution.
    // Even a tie or cooldown is a policy decision, never authority for a second repair.
    pub(super) fn index_failure(
        &mut self,
        engine: &Engine,
        project: &str,
        execution: &str,
        repair: &Feedback,
    ) -> Result<()> {
        self.index_origin(engine, project, execution, repair, None)
    }

    pub(super) fn index_origin(
        &mut self,
        engine: &Engine,
        project: &str,
        execution: &str,
        repair: &Feedback,
        sample: Option<&Value>,
    ) -> Result<()> {
        let sources = &repair.sources;
        if sources.is_empty() {
            return Ok(());
        }
        let id = routing::failure_key(execution);
        if one(engine.store.as_ref(), "governance", &id)?
            .value
            .is_some()
        {
            return Ok(());
        }
        let mut data = json!({"execution_id":execution,"sources":sources,
            "requests":repair.requests});
        if let Some(origin) = sample {
            require(
                origin["execution_id"] == execution
                    && ((origin["failure"]["code"] == sampling::FAILURE
                        && origin["test_evidence"]["call_id"] == origin["failure"]["source_ref"]
                        && origin["failure"]["source_ref"].is_string())
                        || (origin["failure"]["code"] == "schema_validation"
                            && origin["failure"]["effect"] == "not_applied"
                            && origin["contract"]["tool_ref"].is_string()
                            && origin["arguments_digest"].is_string())),
                "独立校验与原始调用不匹配",
            )?;
            data["independent_check"] = json!({"instance_id":origin["instance_id"],"step":origin["step"],
                "at":origin["observed_at"],"agent_ref":origin["agent_ref"],"workflow_ref":origin["workflow_ref"],
                "failure":origin["failure"]});
        }
        self.insert(engine, project, routing::CLAIM, id, data)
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
        } else if origin["kind"] == "periodic" {
            let id = text(&origin, "execution_id")?;
            (
                id.clone(),
                json!([id, origin["agent_ref"]]),
                json!(["periodic", origin["workflow_ref"], origin["step"]]),
            )
        } else {
            let step = text(&origin, "execution_id")?;
            // A generated delivery plan has a fresh workflow ID for every
            // owner. Keep it in the evidence, but group the same contracted
            // handoff under the exact authorized baseline and grant revision.
            let workflow = group
                .selected
                .filter(|(_, p)| p.handoff_sampling())
                .map_or_else(
                    || origin["workflow_ref"].clone(),
                    |(_, p)| json!(p.baseline_ref),
                );
            (
                step.clone(),
                json!([step, failure["source_ref"]]),
                json!([workflow, origin["step"], failure["kind"], failure["code"]]),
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
            let periodic = policy
                .1
                .personal()
                .and_then(|m| m.periodic_tasks)
                .filter(|_| origin["kind"] == "periodic");
            let mut daily = None;
            if periodic.is_some() {
                let subject = text(&origin, "subject")?;
                let guard = one(
                    engine.store.as_ref(),
                    "governance",
                    &format!("rsi_periodic:{}", configuration_hash(&(project, subject))),
                )?;
                if self.changes.iter().any(|v| v.resource == guard.resource) {
                    until = u64::MAX;
                } else {
                    self.reads = self.reads.merge([version(&guard)])?;
                    if guard.value.is_some() {
                        let last = restored(engine, &guard)?;
                        until = until.max(last.data["until"].as_u64().unwrap_or(u64::MAX));
                    }
                    daily = Some(guard);
                }
            }
            let status = if current.is_some() {
                "attached"
            } else {
                count += 1;
                if count < u64::from(periodic.unwrap_or(rule.threshold)) {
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
                    if let Some(guard) = daily {
                        let mut row = record(
                            "rsi_periodic",
                            project.into(),
                            Scope::project(project),
                            "周期反思".into(),
                            guard.revision + 1,
                            None,
                            json!({"until":at.saturating_add(86_400_000),"request_id":current}),
                            false,
                        );
                        row.id = guard.resource.id.clone();
                        row.revision = guard.revision + 1;
                        self.changes.push(ResourceChange {
                            resource: guard.resource,
                            value: row.to_storage(),
                        });
                    }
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
            if until == u64::MAX {
                until = at.saturating_add(86_400_000);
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

// Read the existing status index in fixed-size pages. The cursor describes
// a live queue, never a snapshot or an authorization to change the request.
impl Engine {
    pub(super) fn team_page(&self, params: &Value) -> Result<Value> {
        let (index, after) = params["after"]
            .as_str()
            .unwrap_or("0:")
            .split_once(':')
            .ok_or_else(|| err("invalid_params", "无效的队列游标"))?;
        let start = index
            .parse::<usize>()
            .map_err(|_| err("invalid_params", "无效的队列位置"))?;
        let states = ImprovementStatus::ACTIVE
            .into_iter()
            .chain([ImprovementStatus::Blocked, ImprovementStatus::Finished]);
        require(
            start < ImprovementStatus::ACTIVE.len() + 2,
            "队列位置超出范围",
        )?;
        let mut items = vec![];
        let mut next = Value::Null;
        for (i, state) in states.enumerate().skip(start) {
            let status = json!(state);
            let page = self.store.runtime_record_page(
                REQUEST,
                status.as_str().unwrap_or_default(),
                (i == start).then_some(after),
            )?;
            for id in page.ids {
                if items.len() == 16 {
                    let last = items
                        .last()
                        .filter(|r: &&Value| r["status"] == status)
                        .and_then(|r| r["id"].as_str())
                        .unwrap_or("");
                    next = json!(format!("{i}:{last}"));
                    break;
                }
                let detail = self.query_workflow_improvement(&json!({"id":id}))?;
                if params["exclude_diagnoses"] == true
                    && detail["data"]["policy_id"] == triage::DIAGNOSIS
                    && detail["data"]["proposal_execution_id"].is_string()
                {
                    continue;
                }
                if detail["data"]["status"] == status {
                    items.push(team_row(&detail));
                }
            }
            if !next.is_null() {
                break;
            }
            if let Some(cursor) = page.next_after {
                next = json!(format!("{i}:{cursor}"));
                break;
            }
        }
        Ok(json!({"items":items,"next_after":next}))
    }
}

fn team_row(detail: &Value) -> Value {
    let d = &detail["data"];
    let p = &d["policy"];
    let allocations = d["allocations"].as_array().map_or(&[][..], Vec::as_slice);
    let tokens = allocations.iter().try_fold(0u64, |sum, a| {
        (a["state"] == "settled" && a["usage"]["unknown_usage_turns"] == 0).then_some(())?;
        sum.checked_add(a["usage"]["known_tokens"].as_u64()?)
    });
    let reverted =
        detail["rollback"].is_object() || detail["restore"]["data"]["rollback"].is_object();
    let adopted = d["adoption"]["selection_id"].is_string() || d["release"]["adoption"].is_object();
    let used = d["use_receipt"]["run_id"].is_string() || d["release"]["rerun"].is_object();
    let mut row = json!({"id":detail["id"],"status":d["status"],"reason_code":d["reason_code"],
        "outcome":d["outcome"],"policy_id":d["policy_id"],"asset_key":d["asset_key"],
        "proposer_ref":p["proposer_ref"],"role_ref":d["origin"]["manager"]["role_ref"].as_str()
            .or_else(||p["matching"]["role_ref"].as_str()),"agent_ref":p["skill"]["agent_ref"],
        "attempt":d["attempt"],"runs":allocations.len(),"turns":d["reserved_turns"],"tokens":tokens,
        "generated":d["candidate_ref"].is_string() || d["release"]["candidate"].is_object(),
        "verified":d["adoption_preview"].is_object() || d["release"]["verification_digest"].is_string(),
        "adopted":adopted,"used":used,"reverted":reverted,"acknowledged":d["feedback_output"].is_object(),
        "previous_selection_id":d["adoption"]["previous_selection_id"],"selection_id":d["adoption"]["selection_id"],
        "origin_run":d["origin"]["instance_id"],"use_run":d["use_receipt"]["run_id"],
        "candidate_ref":d["candidate_ref"],"proposal_run":d["proposal_execution_id"],
        "review_run":d["independent_review"]["run_id"],"feedback_run":d["feedback_execution_id"],
        "reviewer_ref":d["independent_review"]["output"]["agent_revision_id"],
        "release_probe":d["release"]["rerun"]["probe_digest"]});
    let report = &d["evaluation_report"];
    if let Some(cases) = report["cases"].as_array() {
        let holdouts = cases.iter().filter(|c| c["class"] == "holdout").count();
        let summarize = |side: &str, receipts: &str| {
            let sum = |key: &str| {
                cases
                    .iter()
                    .try_fold(0u64, |n, c| n.checked_add(c[side][key].as_u64()?))
            };
            let waits = d[receipts].as_array().and_then(|rows| {
                rows.iter().try_fold(0u64, |n, r| {
                    n.checked_add(r["first_start_wait_ms"].as_u64()?)
                })
            });
            let original = &report["cases"][0][side];
            json!({"passed":sum("successes"),"attempts":sum("attempts"),"interventions":sum("interventions"),
                "original_failures":original["attempts"].as_u64().zip(original["successes"].as_u64()).and_then(|(n,k)|n.checked_sub(k)),
                "elapsed_ms":sum("elapsed_ms"),"first_start_wait_ms":waits,"cost_micros":sum("cost_micros")})
        };
        row["comparison"] = json!({"holdouts":holdouts,"currency":report["currency"],"decision":report["decision"],
            "baseline":summarize("baseline","baseline_verification"),"candidate":summarize("candidate","verification"),
            "eligible_for_followup":adopted && used && !reverted && d["feedback_output"].is_object()
                && (d["outcome"]=="accepted" || d["outcome"]=="rerun_confirmed") &&
                report["decision"]=="eligible" && d["independent_review"]["receipt"]["approve"]==true});
    }
    row
}
