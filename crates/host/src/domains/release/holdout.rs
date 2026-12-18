//! A separately supplied acceptance set stays in the owning project. The
//! candidate receives the two inputs only. Neither answer nor input refs
//! become workflow bindings, delegated artifacts, or manager context.
use super::*;

const TAG: &str = "decision-holdout:material.process";
const PRIVATE: &str = "devdesk.release.holdout.v1";
pub(super) fn managed(h: &WorkflowHeaderFacts) -> bool {
    let steps = &h.instance.plan.document.steps;
    let gates = [
        "required-decision:requirements",
        "required-decision:acceptance",
    ];
    let valid = gates.into_iter().all(|tag| {
        let mut selected = steps.iter().filter(|s| s.tags.iter().any(|t| t == tag));
        let Some(s) = selected.next() else {
            return false;
        };
        s.confirmation == devdesk_domain::ConfirmationPolicy::Human
            && !s.allow_completion_override
            && selected.next().is_none()
    });
    valid && steps.iter().any(|s| matches!(
        &s.executor,
        devdesk_domain::StepExecutor::Tool { tool_ref, arguments, .. }
        if (tool_ref == "builtin-tool-package-prepare:1" || tool_ref == "builtin-tool-package-prepare:2")
            && arguments.contains_key("plan")
    ))
}
// Both direct confirmation and approval via the controller write the same
// immutable result. Witness it even if the manager has not yet accepted it.
fn before_acceptance(
    engine: &Engine,
    h: &WorkflowHeaderFacts,
) -> Result<Option<Vec<ResourceVersion>>> {
    let Some(acceptance) = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.tags.iter().any(|t| t == "required-decision:acceptance"))
    else {
        return Ok(None);
    };
    let mut reads = vec![devdesk_core::extension_runtime::version(&h.header)];
    for step in h.instance.steps.iter().filter(|s| s.step == acceptance.key) {
        let (witness, signed) = confirmation(engine, step)?;
        if signed.is_some()
            || matches!(
                step.status,
                StepExecutionStatus::Completed | StepExecutionStatus::Skipped
            )
        {
            return Ok(None);
        }
        reads.push(witness);
    }
    Ok(Some(reads))
}
pub(super) fn required(h: &WorkflowHeaderFacts) -> bool {
    h.instance.plan.document.steps.iter().any(|s| {
        s.tags.iter().any(|t| t == "required-decision:acceptance")
            && s.tags.iter().any(|t| t == TAG)
    })
}
fn signed_output(h: &WorkflowHeaderFacts) -> Option<&str> {
    let definition = h
        .instance
        .plan
        .document
        .steps
        .iter()
        .find(|s| s.tags.iter().any(|t| t == "required-decision:requirements"))?;
    h.instance
        .steps
        .iter()
        .find(|s| s.step == definition.key && s.status == StepExecutionStatus::Completed)?
        .outputs
        .get("result")
        .map(String::as_str)
}

fn valid_day(day: &str) -> bool {
    if day.len() != 10
        || !day.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 4 | 7) {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
    {
        return false;
    }
    let year = day[0..4].parse::<u32>().unwrap_or(0);
    let month = day[5..7].parse::<u32>().unwrap_or(0);
    let date = day[8..10].parse::<u32>().unwrap_or(0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100)) => {
            29
        }
        2 => 28,
        _ => 0,
    };
    year > 0 && (1..=days).contains(&date)
}

fn submission_key(root: &str, proof: &str) -> String {
    format!("submission:{root}:{}", configuration_hash(&proof))
}
fn verdict_key(input: &Value, candidate: &Value) -> String {
    format!(
        "verdict:{}",
        configuration_hash(&(
            &input["fingerprint"],
            &candidate["build_id"],
            &candidate["archive"]["sha256"]
        ))
    )
}

pub(in crate::domains) fn submit(
    workspace: &Workspace,
    p: &Value,
    origin: workspace::RequestOrigin<'_>,
) -> Result<Value> {
    let project = text(p, "project_id")?;
    let context = origin.context(Some(project.to_owned()))?;
    let operator = context
        .operator_identity()
        .ok_or_else(|| err("permission_denied", "请由业务验收人单独提交留验组"))?;
    let root = text(p, "root")?;
    require(uuid::Uuid::parse_str(root).is_ok(), "无效的运行标识")?;
    let engine = workspace.project_engine(Some(project))?;
    let h = WorkflowHeaderFacts::read(&engine, root)?;
    require(managed(&h), "仅支持具备受管构建及两次独立确认的流程")?;
    require(
        required(&h) || p["opt_in"] == true,
        "早期事项须明确选择参加留验",
    )?;
    let (proof, requirements) = approved(&engine, root, "required-decision:requirements")?;
    let output = text(p, "requirements_output")?;
    require(
        signed_output(&h) == Some(output),
        "完整需求已经换版，请刷新后提交",
    )?;
    let cmd = command_identity(p)?;
    let key = submission_key(root, &proof);
    let fingerprint = configuration_hash(&(
        root,
        &proof,
        output,
        cmd,
        &operator.subject_id,
        &p["day"],
        &p["materials"],
        &p["expected"],
    ));
    if let Some(row) = engine.store.extension_state_get(PRIVATE, &key)? {
        require(
            row.value["fingerprint"] == fingerprint,
            "该版需求的留验组已固定，不能覆盖",
        )?;
        enqueue(&engine, root, &proof)?;
        return Ok(json!({"sealed":true,"fingerprint":fingerprint}));
    }
    let mut reads = before_acceptance(&engine, &h)?
        .ok_or_else(|| err("invalid_params", "已确认的验收不能追加留验"))?;
    reads.push(decisions::active(&engine, &proof)?);
    let day = text(p, "day")?;
    require(
        valid_day(day) && requirements["day"] != day,
        "留验日期须与公开试算日期不同",
    )?;
    let public: Vec<MaterialRef> =
        serde_json::from_value(requirements["materials"].clone()).map_err(storage)?;
    let mut files: Vec<MaterialRef> = serde_json::from_value(p["materials"].clone())
        .map_err(|_| err("invalid_params", "请上传两份留验明细"))?;
    let answer: MaterialRef = serde_json::from_value(p["expected"].clone())
        .map_err(|_| err("invalid_params", "请上传独立预期工作簿"))?;
    require(
        (2..=3).contains(&public.len())
            && files.len() == 2
            && files.iter().all(|m| m.purpose == "holdout:input")
            && answer.purpose == "holdout:expected",
        "请分别上传两份留验输入和一份独立预期",
    )?;
    let mut digests = public
        .iter()
        .map(|m| m.sha256.clone())
        .collect::<std::collections::BTreeSet<_>>();
    for file in files.iter().chain([&answer]) {
        require(
            file.project_id == project
                && file.name.to_ascii_lowercase().ends_with(".xlsx")
                && digests.insert(file.sha256.clone()),
            "留验文件须为本项目不重复的工作簿，不能复用公开样本",
        )?;
        engine.validate_material(file)?;
    }
    // The approved template is shared. An independent answer is never a template.
    if let Some(template) = public.get(2) {
        files.push(template.clone());
    }
    require(
        files
            .iter()
            .chain([&answer])
            .map(|m| m.size as u128)
            .sum::<u128>()
            <= MaterialRef::MAX_BYTES as u128,
        "留验组含模板总量不得超过 64 MiB",
    )?;
    let submission = json!({"project_id":project,"root":root,"requirements":proof,"requirements_output":output,"fingerprint":fingerprint,"day":day,
        "materials":files,"expected":answer,"submitted_by":operator.subject_id,"submitted_at":now()});
    let resource = ResourceKey::extension_state(PRIVATE, &key);
    reads.push(ResourceVersion {
        resource: resource.clone(),
        revision: 0,
    });
    engine.store.commit_changes(&PreparedChangeSet {
        command_id: format!("holdout:{cmd}"),
        fingerprint: fingerprint.clone(),
        read_set: ReadSet::new(reads)?,
        changes: vec![ResourceChange {
            resource,
            value: json!({"value":submission}),
        }],
        result: json!({"sealed":true,"fingerprint":fingerprint}),
        time: now() as i64,
    })?;
    enqueue(&engine, root, &proof)?;
    Ok(json!({"sealed":true,"fingerprint":fingerprint}))
}

fn trial(engine: &Engine, input: &Value, candidate: &Value) -> Result<Value> {
    let project = text(input, "project_id")?;
    let archive: MaterialRef =
        serde_json::from_value(candidate["archive"].clone()).map_err(storage)?;
    require(
        archive.project_id == project
            && archive.purpose == "package"
            && archive.sha256 == candidate["manifest"]["archive_sha256"]
            && archive.size <= MAX_ARCHIVE as u64,
        "留验候选与试装版本不符",
    )?;
    let bytes = engine.read_material(&archive)?;
    let scratch = crate::materials::scratch(engine)?;
    let path = scratch.path().join("candidate.zip");
    fs::write(&path, bytes).map_err(storage)?;
    let expected: MaterialRef =
        serde_json::from_value(input["expected"].clone()).map_err(storage)?;
    let params =
        json!({"materials":input["materials"],"day":input["day"],"plan":candidate["plan"]});
    let (result, sample) = isolated_trial(
        engine,
        project,
        &params,
        &candidate["manifest"],
        &path,
        Some(&expected),
    )?;
    let trial = &result["trial"];
    let check = &trial["comparison"];
    let public = &candidate["trial"]["trial"];
    require(
        check["verified"] == true
            && check["expected_sha256"] == expected.sha256
            && check["actual_sha256"] == sample.sha256
            && check["checked_cells"].as_u64().is_some_and(|n| n > 0)
            && trial["project_id"] != public["project_id"]
            && trial["execution_id"] != public["execution_id"],
        "留验须在独立项目实际运行并核对预期",
    )?;
    Ok(
        json!({"state":"passed","sample":sample,"checked_cells":check["checked_cells"],
        "execution_id":trial["execution_id"],"receipt":configuration_hash(&(&input["fingerprint"],&candidate["build_id"],trial))}),
    )
}

// Both arrival orders use the same durable work index. Completed submissions
// and historical builds never get scanned by the maintenance worker.
pub(super) fn enqueue(engine: &Engine, root: &str, proof: &str) -> Result<()> {
    let submission = submission_key(root, proof);
    let Some(row) = engine.store.extension_state_get(PRIVATE, &submission)? else {
        return Ok(());
    };
    for build in engine
        .store
        .extension_state_list(NS, Some(&format!("build:{root}:")), 100)?
    {
        if build.value["requirements"] != proof {
            continue;
        }
        let key = verdict_key(&row.value, &build.value);
        let pending = format!("queue:{key}");
        if engine.store.extension_state_get(PRIVATE, &key)?.is_none()
            && engine
                .store
                .extension_state_get(PRIVATE, &pending)?
                .is_none()
        {
            let request = json!({"submission":submission,"build":build.key});
            if let Err(e) = engine
                .store
                .extension_state_put(PRIVATE, &pending, Some(0), &request)
                && engine
                    .store
                    .extension_state_get(PRIVATE, &pending)?
                    .is_none()
            {
                return Err(e);
            }
        }
    }
    Ok(())
}

pub(crate) fn pending(engine: &Engine) -> Result<bool> {
    Ok(!engine
        .store
        .extension_state_list(PRIVATE, Some("queue:"), 1)?
        .is_empty())
}

pub(crate) fn tick(engine: &Engine) -> Result<()> {
    for entry in engine
        .store
        .extension_state_list(PRIVATE, Some("queue:"), 32)?
    {
        let row = engine
            .store
            .extension_state_get(PRIVATE, text(&entry.value, "submission")?)?
            .ok_or_else(|| err("storage", "留验组缺失"))?;
        let build = engine
            .store
            .extension_state_get(NS, text(&entry.value, "build")?)?
            .ok_or_else(|| err("storage", "留验候选缺失"))?;
        let input = &row.value;
        let root = text(input, "root")?;
        let candidate = &build.value;
        let key = verdict_key(input, candidate);
        if decisions::withdrawal(engine, text(input, "requirements")?)?.is_some() {
            engine
                .store
                .extension_state_delete(PRIVATE, &entry.key, Some(entry.revision))?;
            continue;
        }
        if engine.store.extension_state_get(PRIVATE, &key)?.is_none() {
            let Ok((proof, requirements)) =
                approved(engine, root, "required-decision:requirements")
            else {
                continue;
            };
            if proof != input["requirements"] || requirements["plan"] != candidate["plan"] {
                engine
                    .store
                    .extension_state_delete(PRIVATE, &entry.key, Some(entry.revision))?;
                continue;
            }
            let mut verdict = match trial(engine, input, candidate) {
                Ok(passed) => passed,
                Err(e) if e.retryable_conflict() => continue,
                Err(e) if e.code == "holdout_difference" => {
                    json!({"state":"failed","difference":"实际工作簿与独立预期不一致","location":e.context.first().map(|x|&x.details)})
                }
                Err(_) => json!({"state":"failed","difference":"留验文件或隔离试装未通过核验"}),
            };
            verdict["archive_sha256"] = candidate["archive"]["sha256"].clone();
            verdict["build_id"] = candidate["build_id"].clone();
            let _guard = decisions::guard(root)?;
            if decisions::withdrawal(engine, &proof)?.is_none() {
                engine
                    .store
                    .extension_state_put(PRIVATE, &key, Some(0), &verdict)?;
            }
        }
        engine
            .store
            .extension_state_delete(PRIVATE, &entry.key, Some(entry.revision))?;
        return Ok(());
    }
    Ok(())
}

pub(super) fn require_passed(
    engine: &Engine,
    root: &str,
    h: &WorkflowHeaderFacts,
    proof: &str,
    candidate: &Value,
) -> Result<Vec<ResourceVersion>> {
    let key = submission_key(root, proof);
    let submission = ResourceKey::extension_state(PRIVATE, &key);
    let Some(input) = engine.store.extension_state_get(PRIVATE, &key)? else {
        require(!required(h), "验收前请单独提交留验组")?;
        return Ok(vec![ResourceVersion {
            resource: submission,
            revision: 0,
        }]);
    };
    let verdict = engine
        .store
        .extension_state_get(PRIVATE, &verdict_key(&input.value, candidate))?
        .ok_or_else(|| err("invalid_params", "留验尚未完成"))?;
    require(
        verdict.value["state"] == "passed"
            && verdict.value["archive_sha256"] == candidate["archive"]["sha256"]
            && verdict.value["build_id"] == candidate["build_id"],
        "该候选未通过留验，不能签署",
    )?;
    let sample: MaterialRef =
        serde_json::from_value(verdict.value["sample"].clone()).map_err(storage)?;
    engine.validate_material(&sample)?;
    Ok(vec![
        ResourceVersion {
            resource: submission,
            revision: input.revision,
        },
        ResourceVersion {
            resource: ResourceKey::extension_state(PRIVATE, &verdict.key),
            revision: verdict.revision,
        },
    ])
}

pub(super) fn view(
    engine: &Engine,
    root: &str,
    h: &WorkflowHeaderFacts,
    builds: &[ExtensionRecord],
    decisions: &[Value],
) -> Result<Value> {
    let mandatory = required(h);
    if !mandatory && !managed(h) {
        return Ok(json!({"required":false}));
    }
    let Some(output) = signed_output(h) else {
        return Ok(json!({"required":mandatory,"state":"waiting_requirements"}));
    };
    let Ok((proof, _)) = approved(engine, root, "required-decision:requirements") else {
        return Ok(json!({"required":mandatory,"state":"waiting_requirements"}));
    };
    let mut view = json!({"required":true,"state":"required","requirements_output":output});
    let Some(submission) = engine
        .store
        .extension_state_get(PRIVATE, &submission_key(root, &proof))?
    else {
        if !mandatory {
            return Ok(if before_acceptance(engine, h)?.is_some() {
                json!({"required":false,"can_opt_in":true,"state":"required","requirements_output":output})
            } else {
                json!({"required":false})
            });
        }
        return Ok(view);
    };
    let input = &submission.value;
    view["day"] = input["day"].clone();
    view["state"] = json!("pending");
    let target = decisions
        .iter()
        .find(|d| d["kind"] == "acceptance")
        .map(|d| &d["data"]);
    if let Some(build) = builds.iter().map(|b| &b.value).find(|b| {
        b["requirements"] == proof
            && target.is_none_or(|t| {
                t["archive_sha256"] == b["archive"]["sha256"]
                    && t["sample_sha256"] == b["sample"]["sha256"]
            })
    }) {
        view["archive_sha256"] = build["archive"]["sha256"].clone();
        if let Some(verdict) = engine
            .store
            .extension_state_get(PRIVATE, &verdict_key(input, build))?
        {
            for field in [
                "state",
                "sample",
                "execution_id",
                "receipt",
                "checked_cells",
                "difference",
                "location",
            ] {
                if let Some(v) = verdict.value.get(field) {
                    view[field] = v.clone();
                }
            }
        }
    }
    Ok(view)
}
