//! A project-authorized executor observes a precommitted action. No process runs inside the Host.
use super::*;
use ImprovementEvent as Event;
pub(super) const RESTORE: &str = "project_improvement_restore";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReleaseGrant {
    executor_key: String,
    executor_signature: String,
    pub(super) limits: BTreeMap<String, u64>,
    publisher_key: String,
    pub(super) baseline: ArtifactProof,
    recipe_digest: String,
    dataset_digest: String,
    port: u16,
    source_pointer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_profile: Option<Value>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ArtifactProof {
    source: String,
    pub(super) sha256: String,
    signature: String,
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

impl ReleaseGrant {
    pub(super) fn require_source_profile(&self, engine: &Engine, project: &str) -> Result<()> {
        let scope = self.source_profile.as_ref().ok_or_else(|| {
            err(
                "configuration_required",
                "请从本机源码服务取得绑定当前项目和目标的授权",
            )
        })?;
        let actual = engine.store.project_metadata()?;
        require(
            actual.id == project && scope["project_id"] == project,
            "源码授权项目不符",
        )?;
        let bindings: Vec<_> = crate::registered_engine_extensions()
            .into_iter()
            .filter_map(|ext| ext.source_release_binding(&actual, scope).transpose())
            .collect::<Result<_>>()?;
        let [[origin, target]] = bindings.as_slice() else {
            return Err(err(
                "configuration_required",
                "当前连接没有唯一的源码发布目标",
            ));
        };
        require(
            [project, origin.as_str(), target.as_str()]
                .iter()
                .all(|s| !s.is_empty() && !s.contains(['\r', '\n'])),
            "源码授权标识无效",
        )?;
        let message = format!(
            "devdesk-source-profile-v1\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
            self.recipe_digest,
            self.dataset_digest,
            self.baseline.sha256,
            self.port,
            project,
            origin,
            target
        );
        engine.artifacts.verify_signature(
            &self.executor_key,
            message.as_bytes(),
            &text(scope, "signature")?,
        )
    }

    /// All evidence here belongs to the same, already verified request.
    pub(super) fn preview(&self, request: &ConfigurationRecord) -> Result<Value> {
        let facts = &request.data;
        let project = request
            .scope
            .project_id()
            .ok_or_else(|| err("storage", "发布请求缺少项目"))?;
        let mut preview = json!({
            "action":"adopt","asset":"platform","project_id":project,"request_id":request.id,
            "selection_id":facts["policy"]["selection_ref"],"policy_id":facts["policy_id"],
            "policy_revision":facts["policy_revision"],"candidate_digest":facts["candidate_digest"],
            "from_ref":self.baseline.sha256,"to_ref":facts["release"]["candidate"]["sha256"],
            "source": facts["release"]["candidate"]["source"],"previous_source":self.baseline.source,
            "port":self.port,"dataset_digest":self.dataset_digest,"recipe_digest":self.recipe_digest,
            "delivery_digest":facts["release"]["delivery_digest"],
            "verification_digest":facts["release"]["verification_digest"],
            "review_digest":configuration_hash(&facts["independent_review"]),
            "evidence_digest":facts["independent_review"]["receipt"]["evidence_digest"]
        });
        require(
            preview["candidate_digest"] == preview["to_ref"]
                && preview["to_ref"].is_string()
                && facts["independent_review"]["receipt"]["approve"] == true
                && facts["evaluation_report"]["decision"] == "eligible",
            "切换 Host 前必须独立核验正式候选",
        )?;
        preview["preview_digest"] = json!(configuration_hash(&preview));
        Ok(preview)
    }

    pub(super) fn approved(&self, request: &ConfigurationRecord) -> Result<()> {
        let preview = self.preview(request)?;
        let decision = &request.data["adoption_decision"];
        require(
            request.data["adoption_preview"] == preview
                && decision["decision"] == "accept"
                && decision["request_id"] == request.id
                && decision["actor"].is_object()
                && decision["command_context"].is_string()
                && ["preview_digest", "candidate_digest", "policy_revision"]
                    .iter()
                    .all(|field| decision[*field] == preview[*field]),
            "未取得当前制品、项目和环境的切换批准",
        )
    }

    pub(super) fn validate(&self, engine: &Engine) -> Result<()> {
        require(
            self.executor_key.len() == 44
                && self.publisher_key != self.executor_key
                && self.port > 0
                && digest(&self.dataset_digest)
                && digest(&self.recipe_digest)
                && self.source_pointer.starts_with('/')
                && (1..=16).contains(&self.limits.len())
                && self.limits.iter().all(|(k, v)| !k.is_empty() && *v > 0),
            "发布委托需要独立执行器、数据集、端口及冻结配方",
        )?;
        engine.artifacts.verify_signature(
            &self.executor_key,
            format!("devdesk-recipe-v1\n{}", self.recipe_digest).as_bytes(),
            &self.executor_signature,
        )?;
        self.verify(engine, &self.baseline)
    }

    fn verify(&self, engine: &Engine, proof: &ArtifactProof) -> Result<()> {
        require(
            digest(&proof.sha256)
                && !proof.source.is_empty()
                && !proof.source.contains(['\r', '\n']),
            "制品身份无效",
        )?;
        let message = format!("devdesk-artifact-v1\n{}\n{}", proof.source, proof.sha256);
        engine
            .artifacts
            .verify_signature(&self.publisher_key, message.as_bytes(), &proof.signature)
    }
}

impl ImprovementPolicy {
    pub(super) fn release(&self) -> Option<&ReleaseGrant> {
        self.platform.as_ref()?.release.as_ref()
    }
}

/// A new operation is authorized only by the preceding successful transition.
pub(super) fn arm(data: &mut Value, request: &str, action: &str) {
    let operation_id = configuration_hash(&(
        request,
        action,
        &data["policy_ref"],
        &data["policy_revision"],
        &data["verification_digest"],
        &data["origin"],
        &data["release"],
    ));
    data["release"]["intent"] =
        json!({"action":action,"operation_id":operation_id,"state":"ready","created_at":now()});
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Statement {
    project_id: Id,
    request_id: Id,
    operation_id: Id,
    action: String,
    revision: u64,
    recipe_digest: String,
    status: String,
    observation: Value,
}

fn passed(case: &ImprovementVerificationCase, outputs: &Value) -> Result<bool> {
    let mut passed = true;
    for check in &case.checks {
        let actual = outputs[&check.step][&check.port]
            .pointer(&check.pointer)
            .ok_or_else(|| err("invalid_evidence", "评价缺少原始观测"))?;
        passed &= actual == &check.equals;
    }
    Ok(passed)
}

fn samples(
    data: &mut Value,
    policy: &ImprovementPolicy,
    grant: &ReleaseGrant,
    operation: &str,
    rows: &Value,
) -> Result<()> {
    let rule = policy
        .evaluation
        .as_ref()
        .ok_or_else(|| err("invalid_evidence", "缺少配对计划"))?;
    let cases = &policy.verification_cases;
    let rows = rows
        .as_array()
        .filter(|r| r.len() == cases.len() * rule.repetitions * 2)
        .ok_or_else(|| err("invalid_evidence", "缺少完整配对观测"))?;
    let subjects = [json!(grant.baseline.sha256), data["candidate_ref"].clone()];
    let mut sides = [Vec::new(), Vec::new()];
    for (ordinal, row) in rows.iter().enumerate() {
        let (index, baseline) = rule.slot(ordinal);
        let case = &cases[index];
        let side = usize::from(!baseline);
        let inputs = configuration_hash(&case.inputs);
        require(
            row["ordinal"] == ordinal
                && row["subject"] == subjects[side]
                && row["inputs_digest"] == inputs
                && row["case"] == case.key
                && row["run_id"] == configuration_hash(&(operation, ordinal))
                && grant
                    .limits
                    .keys()
                    .all(|name| row["metrics"][name].is_u64())
                && digest(&text(row, "environment_digest")?),
            "观测顺序、输入、环境、指标预算或制品不匹配",
        )?;
        let sample = EvaluationSample {
            ordinal,
            case: case.key.clone(),
            run_id: text(row, "run_id")?,
            subject: text(row, "subject")?,
            task_digest: configuration_hash(case),
            inputs_digest: inputs,
            environment_digest: text(row, "environment_digest")?,
            passed: passed(case, &row["outputs"])?,
            elapsed_ms: row["elapsed_ms"]
                .as_u64()
                .ok_or_else(|| err("invalid_evidence", "缺少耗时"))?,
            interventions: row["interventions"]
                .as_u64()
                .ok_or_else(|| err("invalid_evidence", "缺少介入计数"))?,
            tokens: row["tokens"].as_u64(),
            cost_micros: row["cost_micros"].as_u64(),
        };
        sides[side].push(json!({"case":case.key,"artifact":sample.subject,"run_id":sample.run_id,
            "passed":sample.passed,"measurement":sample,"metrics":row["metrics"],"output_digest":configuration_hash(&row["outputs"])}));
    }
    let [baseline, candidate] = sides;
    data["baseline_verification"] = json!(baseline);
    data["verification"] = json!(candidate);
    Ok(())
}

impl Statement {
    fn apply(
        &self,
        engine: &Engine,
        policy: &ImprovementPolicy,
        grant: &ReleaseGrant,
        data: &mut Value,
    ) -> Result<Event> {
        let intent = &data["release"]["intent"];
        require(
            self.operation_id == intent["operation_id"]
                && self.action == intent["action"]
                && self.recipe_digest == grant.recipe_digest,
            "回执没有绑定当前授权操作与配方",
        )?;
        let state = intent["state"].as_str().unwrap_or_default();
        match (state, self.status.as_str()) {
            ("ready", "claim") if self.observation.is_null() => {
                data["release"]["intent"]["state"] = json!("claimed");
                return Ok(Event::ReleaseProgress);
            }
            ("claimed", "unknown") if self.observation.is_null() => {
                data["release"]["intent"]["state"] = json!("unknown");
                return Ok(Event::ReleaseProgress);
            }
            ("claimed", "observed") | ("unknown", "reconciled") => {}
            _ => {
                return Err(err(
                    "invalid_evidence",
                    "外部结果未核对，禁止重复派发或越序接纳",
                ));
            }
        }
        let fact = &self.observation;
        let id = &self.request_id;
        let release = &mut data["release"];
        release["intent"] = Value::Null;
        match self.action.as_str() {
            "assess" => {
                require(
                    fact["origin_digest"] == release["origin_digest"]
                        && digest(&text(fact, "capabilities_digest")?)
                        && digest(&text(fact, "modules_digest")?)
                        && !text(fact, "reason")?.trim().is_empty()
                        && fact["capabilities"]
                            .as_object()
                            .is_some_and(|v| !v.is_empty())
                        && !text(fact, "modules")?.trim().is_empty(),
                    "缺少确切缺口、能力目录或责任范围",
                )?;
                release["assessment"] = fact.clone();
                match fact["route"].as_str() {
                    Some("platform") => Ok(Event::GapConfirmed),
                    Some("not_reproduced") => {
                        data["reason"] = fact["reason"].clone();
                        Ok(Event::Stop(ImprovementReason::NotReproduced))
                    }
                    Some("configuration" | "permission" | "composition") => {
                        data["reason"] = fact["reason"].clone();
                        Ok(Event::Stop(ImprovementReason::ExistingCapability))
                    }
                    _ => Err(err("invalid_evidence", "缺口归因不明")),
                }
            }
            "build" => {
                let candidate: ArtifactProof = serde_json::from_value(fact["candidate"].clone())
                    .map_err(|e| err("invalid_evidence", e.to_string()))?;
                grant.verify(engine, &candidate)?;
                require(
                    candidate.sha256 != grant.baseline.sha256
                        && candidate.source != grant.baseline.source
                        && data["delivery_receipt"]["result"].pointer(&grant.source_pointer)
                            == Some(&json!(candidate.source))
                        && fact["delivery_digest"] == data["release"]["delivery_digest"],
                    "候选与基线或正式交付来源不符",
                )?;
                data["candidate_ref"] = json!(candidate.sha256);
                data["candidate_digest"] = json!(candidate.sha256);
                data["candidate"] = json!({"proposal":data["candidate"],"artifact":candidate,"delivery_digest":data["release"]["delivery_digest"]});
                data["release"]["candidate"] = json!(candidate);
                arm(data, id, "verify");
                Ok(Event::ReleaseProgress)
            }
            "verify" => {
                samples(data, policy, grant, &self.operation_id, &fact["samples"])?;
                data["release"]["verification_digest"] = json!(configuration_hash(fact));
                Ok(Event::EvidenceReady)
            }
            "adopt" | "rerun" | "rollback" => {
                let rollback = self.action == "rollback";
                let expected = if rollback {
                    grant.baseline.sha256.clone()
                } else {
                    text(&release["candidate"], "sha256")?
                };
                require(
                    fact["subject"] == expected
                        && fact["dataset_digest"] == grant.dataset_digest
                        && fact["port"] == grant.port
                        && fact["pid"].as_u64().is_some_and(|n| n > 0)
                        && fact["challenge"] == self.operation_id
                        && fact["project_id"] == self.project_id
                        && fact["request_id"] == *id
                        && digest(&text(fact, "probe_digest")?),
                    "运行中的制品、探针、项目或数据集不匹配",
                )?;
                if self.action == "adopt" {
                    release["adoption"] = fact.clone();
                    arm(data, id, "rerun");
                    return Ok(Event::ReleaseProgress);
                }
                let original = policy
                    .verification_cases
                    .first()
                    .ok_or_else(|| err("invalid_evidence", "缺少原例"))?;
                require(
                    fact["origin_digest"] == release["origin_digest"]
                        && passed(original, &fact["outputs"])? != rollback,
                    "原场景复跑结果与确切制品不一致",
                )?;
                if rollback {
                    require(
                        fact["history_digest"] == data["history_digest"],
                        "回退后历史记录不一致",
                    )?;
                    data["rollback"] = fact.clone();
                    return Ok(Event::ReleaseProgress);
                }
                release["rerun"] = fact.clone();
                data["use_receipt"] = fact.clone();
                data["use_receipt"]["passed"] = json!(true);
                data["outcome"] = json!("rerun_confirmed");
                Ok(Event::RerunConfirmed)
            }
            _ => Err(err("invalid_params", "无此授权动作")),
        }
    }
}

pub(super) fn restore_record(request: &ConfigurationRecord) -> Result<ConfigurationRecord> {
    let mut data = json!({"request_id":request.id,"policy_ref":request.data["policy_ref"],
        "policy_revision":request.data["policy_revision"],"history_digest":configuration_hash(&request.data),
        "release":{"origin_digest":request.data["release"]["origin_digest"],"events":[]}});
    arm(&mut data, &request.id, "rollback");
    let mut row = record(
        RESTORE,
        request
            .scope
            .project_id()
            .ok_or_else(|| err("storage", "缺少项目"))?
            .into(),
        request.scope.clone(),
        "恢复上次确认制品".into(),
        1,
        None,
        data,
        false,
    );
    row.id = adoption::fact_id("restore", &request.id);
    Ok(row)
}

impl Engine {
    /// Project-local discovery. A queue item is never authority for a side effect.
    pub(super) fn release_queue(&self, project: &str, after: Option<&str>) -> Result<Value> {
        let page = self
            .store
            .runtime_record_page(REQUEST, "awaiting_release", after)?;
        let mut items = vec![];
        for id in page.ids {
            let row = one(self.store.as_ref(), "governance", &id)?;
            let request = restored(self, &row)?;
            let data = &request.data;
            let intent = &data["release"]["intent"];
            if request.scope == Scope::project(project)
                && request.r#type == REQUEST
                && data["status"] == "awaiting_release"
                && data["policy"]["require_human_decision"] == true
                && intent.is_object()
            {
                items.push(
                    json!({"id":id,"revision":row.revision,"operation_id":intent["operation_id"],
                    "recipe_digest":data["policy"]["platform"]["release"]["recipe_digest"],
                    "state":intent["state"],"action":intent["action"]}),
                );
            }
        }
        Ok(json!({"items":items,"next_after":page.next_after}))
    }

    // An unattended executor sees only the current operation. Assertions,
    // reviewer records, unrelated requests and rollback history stay in Host.
    pub(super) fn release_work(&self, project: &str, id: &str) -> Result<Value> {
        let row = one(self.store.as_ref(), "governance", id)?;
        let request = restored(self, &row)?;
        let data = &request.data;
        let policy = &data["policy"];
        let release = &data["release"];
        let intent = &release["intent"];
        require(
            request.scope == Scope::project(project)
                && request.r#type == REQUEST
                && data["status"] == "awaiting_release"
                && policy["require_human_decision"] == true
                && policy["platform"]["release"].is_object()
                && intent.is_object(),
            "没有已授权的待执行发布操作",
        )?;
        let mut work = json!({"status":"awaiting_release","policy":{"require_human_decision":true,
            "delegation":{"project_id":project},"platform":{"release":policy["platform"]["release"]}},
            "release":{"intent":intent,"origin_digest":release["origin_digest"],"candidate":release["candidate"]}});
        match text(intent, "action")?.as_str() {
            "assess" => work["origin"] = data["origin"].clone(),
            "build" => {
                work["release"]["delivery_digest"] = release["delivery_digest"].clone();
                // Only the delegated executor knows the domain's result contract.
                work["delivery_receipt"] = json!({"result":data["delivery_receipt"]["result"]});
            }
            "verify" => {
                work["policy"]["evaluation"] =
                    json!({"repetitions":policy["evaluation"]["repetitions"]});
                work["policy"]["verification_cases"] = json!(
                    policy["verification_cases"]
                        .as_array()
                        .ok_or_else(|| err("storage", "发布委托缺少用例"))?
                        .iter()
                        .map(|case| json!({"key":case["key"],"inputs":case["inputs"]}))
                        .collect::<Vec<_>>()
                );
            }
            "adopt" | "rerun" => {
                work["origin"] = data["origin"].clone();
                work["policy"]["verification_cases"] =
                    json!([{"inputs":policy["verification_cases"][0]["inputs"]}]);
                let a = &data["adoption_decision"];
                let p = &data["adoption_preview"];
                work["adoption_decision"] = json!({"decision":a["decision"],"request_id":a["request_id"],
                    "candidate_digest":a["candidate_digest"],"preview_digest":a["preview_digest"]});
                work["adoption_preview"] = json!({"recipe_digest":p["recipe_digest"],"dataset_digest":p["dataset_digest"],
                    "port":p["port"],"preview_digest":p["preview_digest"],"to_ref":p["to_ref"]});
            }
            _ => return Err(err("permission_denied", "操作不在发布服务授权范围内")),
        }
        Ok(json!({"id":id,"revision":row.revision,"data":work}))
    }

    pub(crate) fn observe_platform_release(
        &self,
        c: &Command,
        fingerprint: &str,
        context: &InvocationContext,
    ) -> Result<Value> {
        let project = self
            .store
            .project_id()
            .ok_or_else(|| err("project_required", "需要项目"))?;
        context.require_project(&project)?;
        require(
            context.operator_identity().is_some(),
            "仅已认证的操作员可提交签名执行器回执",
        )?;
        if let Some(receipt) = self.store.replay_commit(&c.command_id, fingerprint)? {
            return Ok(receipt.result);
        }
        let raw = text(&c.payload, "statement")?;
        let signature = text(&c.payload, "signature")?;
        let proof: Statement =
            serde_json::from_str(&raw).map_err(|e| err("invalid_evidence", e.to_string()))?;
        require(
            proof.project_id == project
                && Some(&proof.request_id) == c.target.as_ref()
                && c.payload.as_object().is_some_and(|v| v.len() == 2),
            "回执项目或请求不符",
        )?;
        let request = one(self.store.as_ref(), "governance", &proof.request_id)?;
        let rollback = proof.action == "rollback";
        let unattended = context
            .operator_identity()
            .and_then(|actor| actor.grant.as_ref())
            .is_some_and(|grant| grant.role == crate::ProjectRole::ReleaseExecutor);
        require(!unattended || !rollback, "常驻发布服务没有恢复授权")?;
        let row = if rollback {
            let record = one(
                self.store.as_ref(),
                "governance",
                &adoption::fact_id("restore", &proof.request_id),
            )?;
            let historical = restored(self, &request)?;
            let side = restored(self, &record)?;
            require(
                historical.scope == Scope::project(&project)
                    && historical.r#type == REQUEST
                    && historical.data["status"] == "finished"
                    && side.data["history_digest"] == configuration_hash(&historical.data)
                    && self.store.archived_work_cache(
                        &text(&historical.data["delivery_work"], "id")?,
                        true,
                    )? == crate::ports::ArchivedWorkCache::Ready,
                "待原请求完成反馈并归档后再切回",
            )?;
            record
        } else {
            request
        };
        let current = restored(self, &row)?;
        require(
            !unattended || current.data["policy"]["require_human_decision"] == true,
            "常驻服务只能执行绑定人工批准的委托",
        )?;
        if c.expected_revision != Some(row.revision) || proof.revision != row.revision {
            return Err(err("revision_conflict", "发布委托已变化，请核对原操作"));
        }
        require(
            current.scope == Scope::project(&project)
                && if rollback {
                    current.r#type == RESTORE && current.data["request_id"] == proof.request_id
                } else {
                    current.r#type == REQUEST && current.data["status"] == "awaiting_release"
                },
            "当前不是授权发布步骤",
        )?;
        let selected = one(
            self.store.as_ref(),
            "governance",
            &text(&current.data, "policy_ref")?,
        )?;
        let authority = restored(self, &selected)?;
        let active: ImprovementPolicy = authority.decode()?;
        let policy = if !rollback && active.source_scope() {
            let bound = ImprovementPolicy::deserialize(&current.data["policy"])
                .map_err(|e| err("storage", e.to_string()))?;
            require(
                bound.matches_authorization(&authority.data, &current.data),
                "源码任务的独立样本或授权已变化",
            )?;
            bound
        } else {
            active
        };
        let grant = policy
            .release()
            .ok_or_else(|| err("permission_denied", "没有发布委托"))?;
        require(
            policy.enabled
                && authority.scope == current.scope
                && authority.r#type == POLICY
                && authority.data["delegation"]["project_id"] == project
                && effective_policy_revision(&current.data, &selected)
                    == current.data["policy_revision"]
                && (rollback
                    || policy.matches_authorization(&authority.data, &current.data)
                    || (selected.revision != current.data["policy_revision"]
                        && same_delivery_grant(&current.data["policy"], &authority.data))),
            "发布授权已变化",
        )?;
        self.artifacts.verify_signature(
            &grant.executor_key,
            format!("devdesk-release-v1\n{raw}").as_bytes(),
            &signature,
        )?;
        let catalog = self.store.configuration_snapshot()?;
        if proof.status == "claim" {
            if proof.action == "adopt" && policy.requires_human_decision() {
                grant.approved(&current)?;
                require(
                    current.data["adoption_preview"]["selection_id"]
                        == authority.data["selection_ref"],
                    "批准后项目选择已变化，不能沿用原切换决定",
                )?;
            }
            require(
                policy.selection_ref.as_deref()
                    == Some(adoption::current(&catalog.state, &project)?.id.as_str()),
                "项目选择已改变，请重新授权",
            )?;
        }
        let mut data = current.data.clone();
        let event = proof.apply(self, &policy, grant, &mut data)?;
        let context = context.prepare_record("workflow.improvement.release", c);
        let events = data["release"]["events"]
            .as_array_mut()
            .ok_or_else(|| err("storage", "缺少发布历史"))?;
        events.push(json!({"statement":raw,"signature":signature,"command_context":context.resource.id,"time":now()}));
        let next = if rollback {
            let mut changed = current;
            update_record(&mut changed, data);
            changed
        } else {
            driving::transition(
                &current,
                &row,
                &selected,
                event,
                data,
                &driving::command_id(&current, event),
            )?
        };
        let mut reads = vec![
            version(&row),
            version(&selected),
            ResourceVersion {
                resource: ResourceKey::new("catalog_clock", "configuration"),
                revision: catalog.revision,
            },
            ResourceVersion {
                resource: context.resource.clone(),
                revision: 0,
            },
        ];
        let mut changes = vec![
            context,
            ResourceChange {
                resource: row.resource,
                value: self.store.encode_runtime_record(&next)?,
            },
        ];
        // Mark holdouts at first authorization, before any probe can observe the candidate.
        if proof.status == "claim" && proof.action == "verify" {
            for case in policy
                .verification_cases
                .iter()
                .filter(|case| case.class == Some(EvaluationClass::Holdout))
            {
                let mut marker = record(
                    "improvement_exposed",
                    proof.request_id.clone(),
                    next.scope.clone(),
                    "已评价输入".into(),
                    1,
                    None,
                    json!({"input_digest":configuration_hash(&case.inputs),"case_digest":configuration_hash(case),"operation_id":proof.operation_id}),
                    true,
                );
                marker.id = exposure_key(&next.scope, case);
                let resource = ResourceKey::new("governance", &marker.id);
                reads.push(ResourceVersion {
                    resource: resource.clone(),
                    revision: 0,
                });
                changes.push(ResourceChange {
                    resource,
                    value: marker.to_storage(),
                });
            }
        }
        Ok(self.store.commit_changes(&PreparedChangeSet{
            command_id:c.command_id.clone(),fingerprint:fingerprint.into(),read_set:ReadSet::new(reads)?,changes,
            result:json!({"id":proof.request_id,"revision":next.revision,"operation_id":proof.operation_id,"intent":next.data["release"]["intent"]}),
            time:now() as i64,
        })?.result)
    }
}
