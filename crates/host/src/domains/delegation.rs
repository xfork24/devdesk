//! Project-scoped delegation API and same-Host transport. The source keeps the
//! outbox, while only the destination can admit a contract and create its work.
use super::*;
use devdesk_core::{
    Engine, ExtensionRecord,
    extension_runtime::{WorkflowHeaderFacts, WorkflowResources, now},
    workflow_delegation as ledger,
};
use devdesk_domain::{MaterialRef, Result, StepExecutionStatus, configuration_hash, require};
use uuid::Uuid;

#[cfg(test)]
#[path = "delegation/cancel_tests.rs"]
mod cancel_tests;
#[cfg(test)]
#[path = "delegation/chain_tests.rs"]
mod chain_tests;
mod quiet;
#[cfg(test)]
#[path = "delegation/reuse_tests.rs"]
pub(super) mod reuse_tests;
#[cfg(test)]
#[path = "delegation/round_trip_tests.rs"]
mod round_trip_tests;
mod service;
#[cfg(test)]
#[path = "delegation/structured_tests.rs"]
mod structured_tests;
mod summary;
#[cfg(test)]
#[path = "delegation/summary_tests.rs"]
mod summary_tests;
pub(crate) use quiet::Quiet;
pub(crate) use service::{
    check_service_ticket, report_held_up, service_answer, service_binding, service_stop,
};

fn field<'a>(input: &'a Value, key: &str) -> Result<&'a str> {
    input[key]
        .as_str()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| err("invalid_params", format!("缺少 {key}")))
}
fn id(input: &Value) -> Result<&str> {
    let id = field(input, "delegation_id")?;
    require(
        id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "委托标识无效",
    )?;
    Ok(id)
}
pub(super) fn emit_delegation_wakeup_event(
    engine: &Engine,
    root: &str,
    event_key: &str,
    change: Value,
) {
    let event_command = format!("delegation-wakeup:{event_key}");
    let detail = json!({
        "root_instance_id": root,
        "instance_id": root,
        "change": change,
    });
    let fingerprint = configuration_hash(&(&event_command, &detail));
    match engine.store.replay_commit(&event_command, &fingerprint) {
        Ok(Some(_)) => return,
        Ok(None) => {}
        Err(error) => {
            eprintln!(
                "delegation wakeup replay check failed for root {root} ({event_key}): {}",
                error.message
            );
            return;
        }
    }
    let event = ResourceKey::new("event_entry", format!("delegation-wakeup:{event_key}"));
    let now_ms = now();
    let Ok(read_set) = ReadSet::new(vec![ResourceVersion {
        resource: event.clone(),
        revision: 0,
    }]) else {
        return;
    };
    let commit = PreparedChangeSet {
        command_id: event_command,
        fingerprint,
        read_set,
        changes: vec![ResourceChange {
            resource: event,
            value: json!({
                "target": root,
                "kind": "workflow.runtime",
                "time": now_ms,
                "detail": detail.to_string(),
            }),
        }],
        result: json!({
            "wakeup": true,
            "root": root,
            "event_key": event_key,
        }),
        time: now_ms as i64,
    };
    if let Err(error) = engine.store.commit_changes(&commit) {
        eprintln!(
            "delegation wakeup commit failed for root {root} ({event_key}): {}",
            error.message
        );
    }
}

fn notify_sources_entry_published(
    workspace: &Workspace,
    destination: &str,
    entry_name: &str,
    sources: &[String],
    revision: u64,
) {
    for source_project in sources {
        if source_project == destination {
            continue;
        }
        let Ok(source_engine) = workspace.project_engine(Some(source_project)) else {
            continue;
        };
        let mut seen = std::collections::BTreeSet::new();
        for status in ["queued", "running", "failed"] {
            let Ok(records) = source_engine.pending_runtime_records("workflow_instance", status)
            else {
                continue;
            };
            for record in records {
                let root_id = record.resource.id;
                if !seen.insert(root_id.clone()) {
                    continue;
                }
                let Ok(header) = WorkflowHeaderFacts::read(&source_engine, &root_id) else {
                    continue;
                };
                if header.instance.root_instance_id != header.record.id
                    || header.instance.cancel_requested
                {
                    continue;
                }
                let event_key =
                    format!("entry-published:{destination}:{entry_name}:{revision}:{root_id}");
                emit_delegation_wakeup_event(
                    &source_engine,
                    &root_id,
                    &event_key,
                    json!({
                        "kind": "delegation.entry_published",
                        "destination": destination,
                        "entry": entry_name,
                        "revision": revision,
                    }),
                );
            }
        }
    }
}

/// An Agent sees only the handoffs belonging to its own workflow root.
pub(super) fn inspect(
    engine: &Engine,
    request: &devdesk_core::PlatformToolRequest,
) -> Result<Value> {
    let mut result = ledger::inspect_bound(
        engine,
        &request.project_id,
        &request.owner_id,
        &request.instance_id,
        &request.arguments,
    )?;
    if request.arguments.get("delegation_id").is_none() {
        for p in protocol::registered() {
            p.decorate_inspect(engine, request, &mut result)?;
        }
    } else {
        // Read only the link to a previously signed candidate. Do not grant the
        // recipient's project view or copy the original request into the tool.
        let row = ledger::item(engine, &format!("out:{}", id(&request.arguments)?))?;
        require(
            result["revision"] == row.revision,
            "原委托已有进展，请按原票刷新，勿重发",
        )?;
        if let Some(link) = protocol::of_ticket(&row.value).and_then(|p| p.link(&row.value)) {
            result["repair_of"] = link;
        }
    }
    Ok(result)
}

/// Whether `execution` of `root` may withdraw this ticket now. `Ok(false)` means
/// it already did (a repeated tool call); an error names why it may not.
fn withdraw_allowed(ticket: &Value, root: &str, project: &str, execution: &str) -> Result<bool> {
    require(
        ticket["root"] == root && ticket["source"].as_str() == Some(project),
        "只能撤回本工作发出的委托",
    )?;
    let state = field(ticket, "status")?;
    if matches!(state, "cancelling" | "cancelled")
        && ticket["withdrawn_by"]["execution_id"] == execution
    {
        return Ok(false);
    }
    require(
        matches!(state, "offered" | "received" | "blocked" | "waiting_input"),
        "只能撤回尚未开始或已阻塞、没有结果的委托；正在执行或已有结果的委托请交运营者处理",
    )?;
    Ok(true)
}

/// The ticket a step asks to withdraw, and whether that is still to be done.
fn withdrawal(
    engine: &Engine,
    request: &devdesk_core::PlatformToolRequest,
) -> Result<(String, String, ExtensionRecord, bool)> {
    let member = WorkflowHeaderFacts::read(engine, &request.instance_id)?;
    require(
        member.instance.project_id == request.project_id
            && member.instance.owner_id == request.owner_id,
        "委托撤回超出工作范围",
    )?;
    let id = id(&request.arguments)?.to_owned();
    let reason = field(&request.arguments, "reason")?.to_owned();
    let row = ledger::item(engine, &format!("out:{id}"))?;
    let project = engine.store.project_id().unwrap_or_default();
    let due = withdraw_allowed(
        &row.value,
        &member.instance.root_instance_id,
        &project,
        &request.execution_id,
    )?;
    Ok((id, reason, row, due))
}

/// The issuing workflow withdraws a delegation of its own that has no result
/// yet. It cannot withdraw another root's ticket or work already running there.
pub(super) fn withdraw(
    engine: &Engine,
    request: &devdesk_core::PlatformToolRequest,
) -> Result<Value> {
    // Up to here nothing was written. A refusal that left the effect unknown
    // would keep the asking step from ever ending.
    let (id, reason, row, due) =
        withdrawal(engine, request).map_err(devdesk_domain::Error::technical_not_applied)?;
    if !due {
        return Ok(
            json!({"delegation_id":id,"status":row.value["status"],"revision":row.revision}),
        );
    }
    let next = ledger::update(
        engine,
        &row,
        "cancelling",
        json!({"withdrawn_by":{"execution_id":request.execution_id,
            "instance_id":request.instance_id},"reason":reason}),
    )?;
    Ok(json!({"delegation_id":id,"status":next.value["status"],"revision":next.revision}))
}

pub(super) fn dispatch(
    workspace: &Workspace,
    method: &str,
    p: &Value,
    origin: workspace::RequestOrigin<'_>,
) -> Result<Value> {
    let project = field(p, "project_id")?;
    let engine = workspace.project_engine(Some(project))?;
    if method == "query.workflow_delegation" {
        for protocol in protocol::registered() {
            if let Some(view) = protocol.query_view(&engine, p) {
                return view;
            }
        }
        let prefix = match p["view"].as_str() {
            Some("entries") => "entry:",
            Some("received") => "in:",
            _ => "out:",
        };
        if p.get("delegation_id").is_some() {
            return Ok(json!(ledger::item(
                &engine,
                &format!("{prefix}{}", id(p)?)
            )?));
        }
        let mut rows = ledger::list(&engine, prefix)?;
        if let Some(root) = p["root"].as_str() {
            rows.retain(|r| r.value["root"] == root)
        }
        if p["summary"] == true && prefix != "entry:" {
            // Another project's name is for the operator who runs both; every
            // other reader, including a read-only session, gets the rows alone.
            let name_peers = origin
                .context(Some(project.to_owned()))
                .is_ok_and(|context| {
                    context
                        .operator_identity()
                        .is_some_and(|operator| operator.grant.is_none())
                });
            let items = summary::rows(workspace, rows, prefix == "in:", name_peers)?;
            return Ok(json!({"items":items}));
        }
        return Ok(json!({"items":rows}));
    }
    let context = origin.context(Some(project.to_owned()))?;
    let operator = context
        .operator_identity()
        .filter(|o| o.grant.is_none())
        .ok_or_else(|| err("permission_denied", "委托管理需要经授权的工作台操作员"))?;
    let subject = &operator.subject_id;
    let expected = p["expected_revision"]
        .as_u64()
        .ok_or_else(|| err("invalid_params", "需要当前委托记录修订"))?;
    if method == "workflow.delegation.publish" {
        let mut entry: ledger::Entry = serde_json::from_value(p["entry"].clone())
            .map_err(|e| err("invalid_params", e.to_string()))?;
        let packages = workspace.domain_packages()?;
        require(
            packages
                .workflow_binding(project, &entry.type_ref, &entry.workflow_ref)?
                .is_some(),
            "工作类型与入口没有绑定",
        )?;
        // The package, not the caller, says what kind of work each of its
        // services asks for through this entry.
        let (_, _, services) = packages.service_catalog(project)?;
        entry.service_kinds = services
            .iter()
            .filter(|service| service["delegation_entry"] == entry.name.as_str())
            .filter_map(|service| {
                Some((
                    service["id"].as_str()?.to_owned(),
                    service["delegation_kind"].as_str()?.to_owned(),
                ))
            })
            .collect();
        let entry_name = entry.name.clone();
        let sources = entry.sources.clone();
        let published = ledger::publish(&engine, entry, expected)?;
        let revision = published["revision"].as_u64().unwrap_or(expected + 1);
        notify_sources_entry_published(workspace, project, &entry_name, &sources, revision);
        return Ok(published);
    }
    let id = id(p)?;
    if method == "workflow.delegation.review" {
        return ledger::review(&engine, id, expected, subject, field(p, "report_digest")?);
    }
    let incoming = matches!(
        method,
        "workflow.delegation.accept" | "workflow.delegation.reject"
    );
    let prefix = if incoming { "in" } else { "out" };
    let row = ledger::item(&engine, &format!("{prefix}:{id}"))?;
    let command = field(p, "command_id")?;
    let receipt = json!({"id":command,"digest":configuration_hash(&(method,p,subject))});
    let admission_patch =
        || json!({"operator_command":receipt,"operator":subject,"reason":p["reason"]});
    if row.value["operator_command"]["id"] == command {
        require(
            row.value["operator_command"] == receipt,
            "同一命令不能提交不同的委托决定",
        )?;
        if method == "workflow.delegation.accept"
            && let Some(original) =
                ledger::admission_receipt(&engine, &row.key, expected, &admission_patch())?
        {
            return Ok(original);
        }
        return Ok(json!(row));
    }
    require(row.revision == expected, "委托状态已变化，请刷新")?;
    let state = field(&row.value, "status")?;
    if method == "workflow.delegation.resume" {
        require(
            state == "failed" && row.value["report"]["status"] == "failed",
            "只能续接原工作已恢复的失败回报",
        )?;
        let destination = field(&row.value["request"], "destination")?;
        workspace.require_listed_project(destination)?;
        let target = workspace.project_engine(Some(destination))?;
        let prior = ledger::item(&target, &format!("in:{id}"))?;
        let entry = ledger::item(
            &target,
            &format!("entry:{}", field(&row.value["request"], "entry")?),
        )?;
        let root = field(&row.value, "target_root")?;
        let child = WorkflowHeaderFacts::read(&target, root)?;
        require(
            prior.value["target_root"] == root
                && prior.value["digest"] == row.value["digest"]
                && prior.value["target_owner"] == child.instance.owner_id
                && prior.value["entry_version"] == entry.revision
                && entry.value["sources"]
                    .as_array()
                    .is_some_and(|items| items.contains(&row.value["source"]))
                && matches!(prior.value["status"].as_str(), Some("running" | "failed"))
                && !child.instance.cancel_requested
                && !matches!(
                    child.instance.status,
                    StepExecutionStatus::Failed | StepExecutionStatus::Cancelled
                ),
            "原受托工作尚未恢复或接单授权已变化",
        )?;
        return ledger::resume_observation(&engine, &row, subject, receipt, field(p, "reason")?);
    }
    let next = match method {
        "workflow.delegation.accept" | "workflow.delegation.reject" if state == "received" => {
            let accepted = method.ends_with(".accept");
            ledger::update(
                &engine,
                &row,
                if accepted { "ready" } else { "rejected" },
                admission_patch(),
            )?
        }
        "workflow.delegation.answer" if state == "waiting_input" => {
            let question = &row.value["question"];
            require(
                question["id"] == field(p, "question_id")? && field(p, "input")?.len() <= 8192,
                "问题已变化或答复超出限制",
            )?;
            let basis = &row.value["source_basis"];
            let purpose = match p.get("intent") {
                None if basis.is_null() => "supplement",
                Some(Value::String(intent))
                    if matches!(intent.as_str(), "supplement" | "change_requirements") =>
                {
                    intent
                }
                _ => return Err(err("invalid_params", "请区分补充事实与变更已签业务需求")),
            };
            let materials: Vec<MaterialRef> =
                serde_json::from_value(p.get("materials").cloned().unwrap_or(json!([])))
                    .map_err(|_| err("invalid_params", "补件引用无效"))?;
            require(
                row.value["service_origin"].is_null()
                    || (materials.is_empty() && purpose == "supplement"),
                "服务补问只接受原问题的文字答复",
            )?;
            require(
                basis.get("authorization_digest").is_none() || materials.is_empty(),
                "本次研发只授权公开说明和合成样例，不能追加原件或留样",
            )?;
            for material in &materials {
                require(
                    material.project_id == project && !material.purpose.starts_with("holdout:"),
                    "补件不得跨项目或包含留验材料",
                )?;
                engine.validate_material(material)?;
            }
            let (choice, refs) = answer_structure(p, question)?;
            let mut answer = json!({"question_id":question["id"],"subject":subject,"input":p["input"],"materials":materials,"intent":purpose});
            if let Some(choice) = choice {
                answer["choice"] = json!(choice);
            }
            if !refs.is_empty() {
                answer["refs"] = json!(refs);
            }
            if purpose == "supplement"
                && let Some(protocol) = protocol::of_ticket(&row.value)
            {
                let told = json!([p["input"], answer["refs"]]);
                protocol.check_answer(&engine, &row.value, &told)?;
            }
            if purpose == "change_requirements" {
                require(
                    basis["confirmation_id"].is_string() && basis["output_id"].is_string(),
                    "本委托没有可追溯的原需求签署，请撤销后在来源事项重新申请",
                )?;
                // One ledger write fences any concurrent delivery before
                // cancellation. No changed business input goes to the old run.
                return Ok(json!(ledger::update(
                    &engine,
                    &row,
                    "cancelling",
                    json!({"operator_command":receipt,"operator":subject,"reason":"用户变更已签业务需求，停止旧委托并重新确认",
                    "change_request":answer,"answer":null})
                )?));
            }
            ledger::update(
                &engine,
                &row,
                "answer_pending",
                json!({"operator_command":receipt,"answer":answer}),
            )?
        }
        "workflow.delegation.cancel"
            if matches!(
                state,
                "offered" | "received" | "blocked" | "running" | "waiting_input"
            ) || (row.value["service_origin"].is_object()
                && matches!(state, "answer_pending" | "failed" | "reported")) =>
        {
            ledger::update(
                &engine,
                &row,
                "cancelling",
                json!({"operator_command":receipt,"operator":subject,"reason":field(p,"reason")?}),
            )?
        }
        _ => return Err(err("invalid_params", "当前委托状态不允许此操作")),
    };
    Ok(json!(next))
}

fn handoff(
    engine: &Engine,
    target: &Engine,
    materials: &Value,
    id: &str,
    grants: &[Value],
) -> Result<Value> {
    let list: Vec<MaterialRef> = serde_json::from_value(materials.clone())
        .map_err(|_| err("invalid_params", "材料清单无效"))?;
    let mut copies = vec![];
    for (i, item) in list.iter().enumerate() {
        if let Some(grant) = grants.iter().find(|f| {
            f["origin"]["file_id"] == item.material_id && f["origin"]["sha256"] == item.sha256
        }) {
            engine.validate_material(item)?;
            let reference: MaterialRef = serde_json::from_value(grant["reference"].clone())
                .map_err(|_| err("storage", "委托文件引用无效"))?;
            target.validate_material(&reference)?;
            copies.push(reference);
            continue;
        }
        copies.push(engine.share_material(
            target,
            item,
            &format!("handoff:{id}:{i}"),
            "workflow.delegation",
        )?);
    }
    Ok(json!(copies))
}
fn request_data(o: &Value, entry: &Value) -> Result<Value> {
    let mut data = o["request"]["data"].clone();
    if let Some(p) = protocol::of(&entry["name"]) {
        p.shape_request(o, entry, &mut data)?;
    }
    if let Some(key) = entry["origin_field"].as_str() {
        require(data.get(key).is_none(), "不能指定委托签发来源")?;
        data[key] = json!({"kind":"delegated","delegation_id":o["id"],"source_project":o["source"],"requirement_digest":o["digest"]});
    }
    Ok(data)
}

/// Validate the destination's active contract before consuming a revision,
/// copying any files or reserving a Feature. Admission validates it again.
pub(super) fn validate_offer(w: &Workspace, source: &Engine, ticket: &Value) -> Result<()> {
    let project = field(&ticket["request"], "destination")?;
    w.require_listed_project(project)?;
    let target = w.project_engine(Some(project))?;
    let entry = ledger::item(
        &target,
        &format!("entry:{}", field(&ticket["request"], "entry")?),
    )?
    .value;
    require(
        entry["sources"]
            .as_array()
            .is_some_and(|s| s.contains(&ticket["source"])),
        "当前来源未获接单入口授权",
    )?;
    let protocol = protocol::of(&entry["name"]);
    if let Some(p) = protocol {
        p.validate(source, ticket, &entry)?;
    }
    let packages = w.domain_packages()?;
    let (_, epoch) = packages
        .project_binding(project)?
        .ok_or_else(|| err("domain_inactive", "接收方领域未启用"))?;
    // Include the Host-selected revision in the schema and size checks
    // before the offer consumes a revision or binds the actual ticket.
    let data = if let Some(p) = protocol {
        p.admit(w, &target, ticket, &entry)?;
        request_data(&p.preview(source, ticket)?, &entry)?
    } else {
        request_data(ticket, &entry)?
    };
    packages.validate_entity(
        project,
        epoch,
        (field(&entry, "type_ref")?, &data),
        |_, _, _, _, _| Ok(Value::Null),
    )?;
    if let Some(items) = data["materials"].as_array() {
        for item in items {
            let material: MaterialRef = serde_json::from_value(item.clone())
                .map_err(|_| err("invalid_params", "公开材料引用不完整"))?;
            require(
                !material.purpose.starts_with("holdout:")
                    && material.project_id == ticket["source"],
                "仅可委托本项目的公开材料",
            )?;
            source.validate_material(&material)?;
        }
    }
    Ok(())
}

fn begin(
    workspace: &Workspace,
    source: &Engine,
    target: &Engine,
    row: &ExtensionRecord,
    entry: &Value,
) -> Result<Value> {
    let o = &row.value;
    let id = field(o, "id")?;
    let request = &o["request"];
    let project = field(request, "destination")?;
    let owner = field(o, "target_owner")?;
    let packages = workspace.domain_packages()?;
    let (domain, epoch) = packages
        .project_binding(project)?
        .ok_or_else(|| err("domain_inactive", "接收方领域未启用"))?;
    let kind = field(entry, "type_ref")?;
    let workflow = field(entry, "workflow_ref")?;
    let protocol = protocol::of(&entry["name"]);
    if let Some(p) = protocol {
        p.before_start(workspace, source, o, entry)?;
    }
    let mut data = request_data(o, entry)?;
    if data.get("materials").is_some() {
        let grants = crate::services::ticket_inputs(workspace, o)?;
        data["materials"] = handoff(source, target, &data["materials"], id, &grants)?;
    }
    let context = InvocationContext::domain_frame(Some(project.to_owned()), domain.clone());
    target.ensure_project_configuration()?;
    let saved=packages.validate_entity(project,epoch,(kind,&data),|digest,relations,index,artifacts,schema|{
        let mut payload=json!({"type_ref":kind,"data":data,"relations":{},"index":index,"artifact_fields":artifacts,"require_unstarted":true});
        if let Some(lifecycle)=schema.get("x-devdesk-lifecycle"){payload["lifecycle"]=lifecycle.clone()}
        if let Some(field)=schema.get("x-devdesk-material-list"){payload["material_list"]=field.clone()}
        target.write_domain_entity(digest,relations,&Command{command_id:format!("delegation-entity:{id}"),target:Some(owner.to_owned()),expected_revision:Some(0),payload},&context)
    })?;
    let selection = target.query(
        "query.work_configuration",
        &json!({"owner_id":owner,"view":"start"}),
        1,
    )?;
    let config = &selection["configuration"];
    require(
        config["data"]["workflow_ref"] == workflow
            || config["data"]["base_workflow_ref"] == workflow,
        "目标项目当前选择与委托入口不匹配",
    )?;
    if let Some(p) = protocol {
        p.preflight(entry, config)?;
    }
    // The start command freezes a different configuration ID. Persist the
    // original selection first, so a crash after commit replays the exact receipt.
    let selected = field(config, "id")?;
    let revision = saved["revision"]
        .as_u64()
        .ok_or_else(|| err("storage", "工作未返回修订"))?;
    let digest = packages.with_project(project, epoch, |digest| Ok(digest.to_owned()))?;
    Ok(
        json!({"selection":selected,"target_epoch":epoch,"target_domain":domain,"owner_revision":revision,"start_digest":digest}),
    )
}
fn start_reserved(workspace: &Workspace, row: &ExtensionRecord) -> Result<Value> {
    let ticket = &row.value;
    let id = field(ticket, "id")?;
    let project = field(&ticket["request"], "destination")?;
    let owner = field(ticket, "target_owner")?;
    let packages = workspace.domain_packages()?;
    let domain = field(ticket, "target_domain")?;
    let epoch = ticket["target_epoch"]
        .as_u64()
        .ok_or_else(|| err("storage", "缺少委托代次"))?;
    let selected = field(ticket, "selection")?;
    let revision = ticket["owner_revision"]
        .as_u64()
        .ok_or_else(|| err("storage", "缺少目标工作修订"))?;
    let context = InvocationContext::domain_frame(Some(project.to_owned()), domain.to_owned());
    let started = start_configured_domain_work(
        workspace,
        packages,
        (Some(domain), epoch),
        (project, owner, revision),
        (&format!("delegation-start:{id}"), context),
        (Some(selected), None),
        (json!({}), None),
    )?;
    Ok(
        json!({"target_root":field(&started,"execution_id")?,"target_domain":domain,"target_epoch":epoch,"selection":selected}),
    )
}

fn relay_answer(ticket: &Value) -> Result<Value> {
    let question = &ticket["question"];
    let answer = &ticket["answer"];
    require(question["id"] == answer["question_id"], "原答复问题不一致")?;
    Ok(
        json!({"input":field(answer,"input")?,"subject":field(answer,"subject")?,"question_id":field(question,"downstream")?,
        "materials":answer["materials"],"origin":field(question,"id")?}),
    )
}

fn require_link(parent: &Value, child: &Value) -> Result<()> {
    require(
        parent["question"]["via"] == child["id"]
            && parent["question"]["instance"] == child["root"]
            && parent["target_root"] == child["root"]
            && parent["id"] == child["parent"]
            && parent["request"]["destination"] == child["source"],
        "跨项目追问链已改变",
    )
}

// Intermediate projects have no right to grant their received copies again.
// Follow the live, immutable question chain to the operator's own project
// and grant the attachment directly to the original waiting execution.
fn answer_origin(w: &Workspace, ticket: &Value) -> Result<Arc<Engine>> {
    let mut project = w.project_engine(Some(field(ticket, "source")?))?;
    let mut child = ticket.clone();
    let mut seen = std::collections::BTreeSet::new();
    loop {
        require(seen.insert(field(&child, "id")?.to_owned()), "追问链存在环")?;
        if child["answer"]["origin"].is_null() {
            return Ok(project);
        }
        let id = field(&child, "parent")?;
        let received = ledger::item(&project, &format!("in:{id}"))?.value;
        let from = field(&received, "source")?;
        w.require_listed_project(from)?;
        let origin = w.project_engine(Some(from))?;
        let parent = ledger::item(&origin, &format!("out:{id}"))?.value;
        require_link(&parent, &child)?;
        require(
            parent["status"] == "answer_pending"
                && received["digest"] == parent["digest"]
                && received["target_root"] == parent["target_root"]
                && received["status"] == "running"
                && ledger::within_deadline(&parent, now())
                && relay_answer(&parent)? == child["answer"],
            "上游补件授权已失效",
        )?;
        let header = WorkflowHeaderFacts::read(&origin, field(&parent, "root")?)?;
        require(
            !header.instance.cancel_requested && !header.instance.paused,
            "上游工作已停止",
        )?;
        project = origin;
        child = parent;
    }
}

fn short_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

fn references(value: &Value) -> Option<Vec<Value>> {
    let list = value.as_array()?;
    list.iter()
        .map(|reference| {
            let kind = reference["type"].as_str()?;
            let id = short_text(&reference["id"])?;
            ledger::REFERENCE_TYPES
                .contains(&kind)
                .then(|| json!({"type":kind,"id":id}))
        })
        .collect()
}

/// A recipient's question may be structured: `needs_input` text of the form
/// `@question{"question":…,"kind":…,"options":[{"id","label"}],"refs":[{"type","id"}],
/// "model_revision":…}`. Anything that does not parse exactly stays a plain question,
/// so a malformed one is never dropped or half-read.
fn structured_question(reason: &str) -> Option<Vec<(&'static str, Value)>> {
    let body = reason.trim_start().strip_prefix("@question")?;
    let parsed: Value = serde_json::from_str(body.trim()).ok()?;
    let object = parsed.as_object()?;
    let known = ["question", "kind", "options", "refs", "model_revision"];
    if object.keys().any(|key| !known.contains(&key.as_str())) {
        return None;
    }
    // A bare `{"question"}` is the plain public form services already use; it stays
    // exactly as it was.
    if object.len() == 1 {
        return None;
    }
    let prompt = short_text(&parsed["question"])?;
    let kind = match parsed.get("kind") {
        None => "clarify_fact".to_owned(),
        Some(kind) => kind
            .as_str()
            .filter(|kind| ledger::QUESTION_KINDS.contains(kind))?
            .to_owned(),
    };
    let options = match parsed.get("options") {
        None => Vec::new(),
        Some(list) => {
            let list = list.as_array()?;
            let mut seen = std::collections::BTreeSet::new();
            list.iter()
                .map(|option| {
                    let id = short_text(&option["id"])?;
                    let label = short_text(&option["label"])?;
                    seen.insert(id.clone())
                        .then(|| json!({"id":id,"label":label}))
                })
                .collect::<Option<Vec<_>>>()?
        }
    };
    if kind == "choose_option" && options.is_empty() {
        return None;
    }
    let refs = match parsed.get("refs") {
        None => Vec::new(),
        Some(list) => references(list)?,
    };
    let mut fields = vec![
        ("prompt", json!(prompt)),
        ("kind", json!(kind)),
        ("options", json!(options)),
        ("refs", json!(refs)),
    ];
    if let Some(revision) = parsed.get("model_revision") {
        fields.push(("model_revision", json!(short_text(revision)?)));
    }
    Some(fields)
}

/// The choice and references an answer carries, checked against the question it answers.
fn answer_structure(p: &Value, question: &Value) -> Result<(Option<String>, Vec<Value>)> {
    let options = question["options"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let choice = match p.get("choice") {
        None | Some(Value::Null) => None,
        Some(choice) => {
            let choice = short_text(choice)
                .filter(|choice| options.iter().any(|option| option["id"] == json!(choice)))
                .ok_or_else(|| err("invalid_params", "所选项不在问题提供的选项中"))?;
            Some(choice)
        }
    };
    require(
        choice.is_some() || question["kind"] != "choose_option",
        "选择题需要选择一个选项",
    )?;
    let refs = match p.get("refs") {
        None | Some(Value::Null) => Vec::new(),
        Some(list) => references(list).ok_or_else(|| err("invalid_params", "引用无效"))?,
    };
    Ok((choice, refs))
}

/// The text delivered to the waiting step: the person's words, led by their choice.
fn answer_text(question: &Value, answer: &Value) -> Result<String> {
    let text = field(answer, "input")?;
    let Some(choice) = answer["choice"].as_str() else {
        return Ok(text.to_owned());
    };
    let label = question["options"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|option| option["id"] == json!(choice))
        .and_then(|option| option["label"].as_str())
        .ok_or_else(|| err("invalid_params", "所选项已不在问题的选项中"))?;
    Ok(format!("所选项：{choice}（{label}）\n{text}"))
}

/// The receiving project keeps the questions and answers too: every step of the delegated work
/// reads them there, not only the one that asked. Who answered and the materials stay behind.
fn hand_over_thread(target: &Engine, ticket: &ExtensionRecord) -> Result<()> {
    let Some(local) = ledger::get(target, &format!("in:{}", field(&ticket.value, "id")?))? else {
        return Ok(());
    };
    let mut thread = ticket.value["thread"].clone();
    for message in thread["messages"].as_array_mut().into_iter().flatten() {
        if let Some(message) = message.as_object_mut() {
            message.remove("by");
            message.remove("materials");
        }
    }
    if local.value["thread"]["messages"] == thread["messages"] {
        return Ok(());
    }
    let status = field(&local.value, "status")?.to_owned();
    ledger::update(target, &local, &status, json!({"thread":thread}))?;
    Ok(())
}

fn deliver_answer(
    w: &Workspace,
    source: &Engine,
    target: &Engine,
    ticket: &ExtensionRecord,
) -> Result<()> {
    let q = &ticket.value["question"];
    let answer = &ticket.value["answer"];
    let subject = field(answer, "subject")?;
    let question_id = field(q, "id")?;
    require(answer["question_id"] == question_id, "问题与人答不符")?;
    // Before the step goes on, so that the review of its result finds the answer.
    hand_over_thread(target, ticket)?;
    if let Some(next) = q["via"].as_str() {
        let linked = ledger::item(target, &format!("out:{next}"))?;
        require_link(&ticket.value, &linked.value)?;
        let relay = relay_answer(&ticket.value)?;
        if linked.value["last_answer"] != relay {
            if linked.value["answer"] == relay && linked.value["status"] == "answer_pending" {
                return Ok(());
            }
            require(linked.value["rejected_answer"] != relay, "下游已拒绝原答复")?;
            require(
                linked.value["status"] == "waiting_input"
                    && linked.value["question"]["id"] == q["downstream"],
                "下游追问已改变",
            )?;
            ledger::update(target, &linked, "answer_pending", json!({"answer":relay}))?;
            // Keep the upstream ticket pending until its downstream confirms.
            return Ok(());
        }
        ledger::update(
            source,
            ticket,
            "running",
            json!({"question":null,"last_answer":answer,"answer":null}),
        )?;
        return Ok(());
    }
    let mut payload = q["binding"].clone();
    // A pause may change the control version without changing the question.
    // Refresh that version only for the exact same waiting execution and turn.
    let current = WorkflowHeaderFacts::read(target, field(q, "instance")?)?;
    let mut revision = q["revision"].as_u64();
    if let Some(waiter) =
        current.instance.steps.iter().find(|s| {
            s.id == payload["execution_id"] && s.status == StepExecutionStatus::WaitingInput
        })
    {
        if current.instance.paused {
            return Ok(());
        }
        require(
            current.instance.root_instance_id == ticket.value["target_root"]
                && current.instance.active_plan_revision_id == payload["plan_revision_id"]
                && !current.instance.cancel_requested
                && waiter.reason == q["text"]
                && (q.get("turn_id").is_none() || q["turn_id"] == json!(waiter.turn_id)),
            "等待对象或问题已经改变",
        )?;
        let actual =
            WorkflowResources::read(target.store.as_ref(), field(q, "instance")?, &waiter.id)?;
        payload["expected_step_revision"] = json!(actual.step.revision);
        payload["control_version"] = json!(current.instance.control_version);
        revision = Some(current.record.revision);
    }
    let original = answer_origin(w, &ticket.value)?;
    let transfer = configuration_hash(&(question_id, answer));
    let files = handoff(&original, target, &answer["materials"], &transfer, &[])?;
    let text = answer_text(q, answer)?;
    payload["input"] = json!(text);
    if files.as_array().is_some_and(|v| !v.is_empty()) {
        payload["materials"] = files;
    }
    let command = Command {
        command_id: format!("delegation-answer:{question_id}"),
        target: Some(field(q, "instance")?.to_owned()),
        expected_revision: revision,
        payload,
    };
    let context = InvocationContext::operator(
        target.store.project_id(),
        subject.into(),
        "delegated_answer",
    );
    target.execute_in_context("workflow.step.input", command, &context)?;
    ledger::update(
        source,
        ticket,
        "running",
        json!({"question":null,"last_answer":answer,"answer":null}),
    )?;
    Ok(())
}
fn find_question(
    target: &Engine,
    h: &WorkflowHeaderFacts,
    root: &str,
    remaining: &mut usize,
) -> Result<Option<Value>> {
    let runtime = &h.instance;
    require(
        *remaining > 0 && runtime.root_instance_id == root,
        "跨层等待不属于原根或超出检查范围",
    )?;
    *remaining -= 1;
    for s in &runtime.steps {
        if !matches!(
            s.status,
            StepExecutionStatus::Running | StepExecutionStatus::WaitingInput
        ) || !runtime.plan.document.steps.iter().any(|d| {
            d.key == s.step && matches!(d.executor, devdesk_domain::StepExecutor::Workflow { .. })
        }) {
            continue;
        }
        let children = devdesk_core::extension_runtime::one(
            target.store.as_ref(),
            "workflow_children_source",
            &s.id,
        )?;
        if let Some(group) = children.value {
            require(
                group["immutable"] == true && group["type"] == "workflow_children",
                "无效的子工作流关联",
            )?;
            for child in group["data"]["children"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let child = WorkflowHeaderFacts::read(target, child)?;
                require(
                    child.instance.parent_execution_id.as_ref() == Some(&s.id),
                    "子流程已被替换",
                )?;
                if let Some(q) = find_question(target, &child, root, remaining)? {
                    return Ok(Some(q));
                }
            }
        }
    }
    if let Some(s) = runtime.steps.iter().find(|s| {
        s.status == StepExecutionStatus::WaitingInput
            && !s
                .failure
                .as_ref()
                .is_some_and(|failure| failure.code == "platform_material_needed")
    }) {
        let id = &h.record.id;
        let r = WorkflowResources::read(target.store.as_ref(), id, &s.id)?;
        let binding = json!({"plan_revision_id":runtime.active_plan_revision_id,"control_version":runtime.control_version,
            "expected_step_revision":r.step.revision,"execution_id":s.id,"step":s.step});
        let qid = configuration_hash(&(
            root,
            id,
            &s.id,
            &s.turn_id,
            &s.input_digest,
            &s.reason,
            &runtime.active_plan_revision_id,
        ));
        let mut question = json!({"id":qid,"instance":id,"revision":h.record.revision,"binding":binding,"text":s.reason,"turn_id":s.turn_id});
        if let Some(structured) = structured_question(&s.reason) {
            for (name, value) in structured {
                question[name] = value;
            }
        }
        return Ok(Some(question));
    }
    Ok(None)
}

const MANAGER_STOPPED: &str = "recipient_manager_stopped";

fn observe(target: &Engine, root: &str, ports: &Value) -> Result<Value> {
    let h = WorkflowHeaderFacts::read(target, root)?;
    let runtime = &h.instance;
    let mut report = json!({"root":root,"status":runtime.status,"revision":h.record.revision,"plan_revision":runtime.active_plan_revision_id});
    if runtime.status == StepExecutionStatus::Completed {
        let mut outputs = serde_json::Map::new();
        for (port, binding) in &runtime.plan.document.outputs {
            if !ports
                .as_array()
                .is_some_and(|list| list.iter().any(|p| p == port))
            {
                continue;
            }
            let execution = runtime
                .steps
                .iter()
                .find(|s| s.step == binding.step && s.status == StepExecutionStatus::Completed)
                .ok_or_else(|| err("storage", "委托输出没有已完成来源"))?;
            let output = execution
                .outputs
                .get(&binding.port)
                .ok_or_else(|| err("storage", "委托结果缺少输出"))?;
            outputs.insert(port.clone(),json!({"execution_id":execution.id,"output_id":output,"input_digest":execution.input_digest}));
        }
        require(
            outputs.len() == ports.as_array().map_or(0, Vec::len),
            "受托工作未交付约定端口",
        )?;
        report["outputs"] = Value::Object(outputs);
    } else {
        // A nested handoff keeps its own approval boundaries. Only data questions
        // from this precise ancestry may travel back to the originating operator.
        if let Some(gate) = ledger::get(target, &format!("root:{root}"))? {
            for id in gate.value["pending"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
            {
                let next = ledger::item(target, &format!("out:{id}"))?;
                if next.value["status"] == "waiting_input" && next.value["parent"].is_string() {
                    let child = &next.value["question"];
                    let qid = configuration_hash(&(root, id, &child["id"]));
                    report["question"] = json!({"id":qid,"instance":root,"via":id,"downstream":child["id"],"text":child["text"]});
                    return Ok(report);
                }
            }
        }
        if let Some(question) = find_question(target, &h, root, &mut 256)? {
            report["question"] = question;
        }
    }
    Ok(report)
}

pub(crate) fn advance(w: &Workspace, source: &Engine, id: &str) -> Result<()> {
    // The Host scheduler and the service cancellation path may both drive this
    // outbox. Exclude an in-flight start before checking for an absent receipt.
    // Recovery after a process loss uses only the durable command and inbox.
    static DRIVING: std::sync::Mutex<std::collections::BTreeSet<String>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    struct Driving<'a>(&'a str);
    impl Drop for Driving<'_> {
        fn drop(&mut self) {
            DRIVING
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(self.0);
        }
    }
    if !DRIVING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.to_owned())
    {
        return Ok(());
    }
    let _guard = Driving(id);
    let out = ledger::item(source, &format!("out:{id}"))?;
    let o = &out.value;
    if o["service_origin"].is_object() {
        return crate::services::controller::drive(w, source, &out);
    }
    let status = field(o, "status")?;
    if matches!(
        status,
        "accepted" | "reported" | "rejected" | "cancelled" | "expired" | "failed"
    ) {
        // A reused ticket never had a receiver to mirror; only its delivery job is cleared.
        if matches!(status, "accepted" | "reported" | "failed") && o["reuse"].is_null() {
            let destination = field(&o["request"], "destination")?;
            let target = w.project_engine(Some(destination))?;
            let receiver = ledger::item(&target, &format!("in:{id}"))?;
            require(
                receiver.value["digest"] == o["digest"]
                    && receiver.value["target_root"] == o["target_root"],
                "收发双方委托不一致",
            )?;
            if receiver.value["status"] != status {
                ledger::update(
                    &target,
                    &receiver,
                    status,
                    json!({"report_digest":o["report_digest"],"accepted_at":o["accepted_at"]}),
                )?;
            }
        }
        // A review atomically renews this job. Compare its version before
        // removing it so that a concurrent review cannot lose its notification.
        if let Some(job) = ledger::get(source, &format!("job:{id}"))?
            && ledger::item(source, &out.key)?.revision == out.revision
        {
            source
                .store
                .extension_state_delete(ledger::NAMESPACE, &job.key, Some(job.revision))?;
        }
        return Ok(());
    }
    // A provider wait, or a person awaited on either side, stops the clock. A receiver that cannot be
    // opened has no wait to report, so the plain deadline still applies.
    if status != "cancelling"
        && let Ok(target) = w.project_engine(Some(field(&o["request"], "destination")?))
        && (ledger::hold_for_provider(source, &target, &out)?.revision != out.revision
            || ledger::hold_for_person(source, &target, &out)?.revision != out.revision)
    {
        return Ok(());
    }
    if status != "cancelling" && !ledger::within_deadline(o, now()) {
        ledger::update(
            source,
            &out,
            "expired",
            json!({"reason":"委托过期，核对在途效果"}),
        )?;
        return Ok(());
    }
    let destination = field(&o["request"], "destination")?;
    w.require_listed_project(destination)?;
    let target = w.project_engine(Some(destination))?;
    if status == "cancelling" {
        // Revoking admission must not prevent stopping an existing child.
        // Never create a new receiver or grant access while cancelling.
        let Some(local) = ledger::get(&target, &format!("in:{id}"))? else {
            if o["target_root"].is_null() && o["target_owner"].is_null() {
                ledger::update(
                    source,
                    &out,
                    "cancelled",
                    json!({"delivery":"not_received"}),
                )?;
                return Ok(());
            }
            // The receiving project removed its record together with the work
            // it started (an operator purged it). Nothing is left to stop, so
            // the cancellation is complete. A receiver whose work still exists
            // without its record is inconsistent and is not settled here.
            if let Some(root) = o["target_root"].as_str() {
                match WorkflowHeaderFacts::read(&target, root) {
                    Err(error) if error.code == "not_found" => {}
                    Err(error) => return Err(error),
                    Ok(_) => {
                        return Err(err(
                            "needs_reconciliation",
                            "已送达的委托缺少收件记录，但受托流程仍在",
                        ));
                    }
                }
            }
            ledger::update(
                source,
                &out,
                "cancelled",
                json!({"delivery":"receiver_removed","target_root":o["target_root"]}),
            )?;
            return Ok(());
        };
        let value = &local.value;
        require(
            value["source"] == o["source"]
                && value["digest"] == o["digest"]
                && value["root"] == o["root"],
            "原委托来源与收件不符",
        )?;
        if value["status"] == "starting" {
            // An interrupted start may already have admitted the target.
            // Do not issue a new start just to discover its identity.
            let digest = match value["start_digest"].as_str() {
                Some(digest) => digest.to_owned(),
                None => w.domain_packages()?.with_project(
                    destination,
                    value["target_epoch"]
                        .as_u64()
                        .ok_or_else(|| err("needs_reconciliation", "缺少原启动代次"))?,
                    |digest| Ok(digest.to_owned()),
                )?,
            };
            let (command, fingerprint) = super::configured_start_key(
                &digest,
                &format!("delegation-start:{id}"),
                (
                    destination,
                    field(value, "target_owner")?,
                    value["owner_revision"]
                        .as_u64()
                        .ok_or_else(|| err("needs_reconciliation", "缺少原启动修订"))?,
                ),
                (Some(field(value, "selection")?), None),
                (&json!({}), None),
            );
            if let Some(receipt) = target.store.replay_commit(&command, &fingerprint)? {
                let started = target.store.restore_runtime_record(&receipt.result)?;
                let root = field(&started, "id")?;
                ledger::update(&target, &local, "running", json!({"target_root":root}))?;
            } else {
                require(
                    value["target_root"].is_null() && o["target_root"].is_null(),
                    "已交付委托缺少原启动凭证",
                )?;
                let proof = json!({"delivery":"not_started","start_command":command});
                ledger::update(&target, &local, "cancelled", proof.clone())?;
                ledger::update(source, &out, "cancelled", proof)?;
            }
            return Ok(());
        }
        if value["status"] == "cancelled"
            && matches!(
                value["delivery"].as_str(),
                Some("not_started" | "planning_cancelled")
            )
        {
            ledger::update(
                source,
                &out,
                "cancelled",
                json!({"delivery":value["delivery"],"start_command":value["start_command"],"target_root":value["target_root"]}),
            )?;
            return Ok(());
        }
        if let Some(root) = value["target_root"].as_str() {
            let h = match WorkflowHeaderFacts::read(&target, root) {
                Err(error) if error.code == "not_found" => {
                    let context = InvocationContext::operator(
                        Some(destination.into()),
                        field(o, "operator")?.into(),
                        "delegated_cancel",
                    );
                    if target.stop_reserved_workflow(
                        field(value, "target_owner")?,
                        root,
                        &context,
                    )? {
                        let proof = json!({"delivery":"planning_cancelled","target_root":root});
                        ledger::update(&target, &local, "cancelled", proof.clone())?;
                        ledger::update(source, &out, "cancelled", proof)?;
                    }
                    return Ok(());
                }
                other => other?,
            };
            if !matches!(
                h.instance.status,
                StepExecutionStatus::Cancelled | StepExecutionStatus::Completed
            ) {
                if !h.instance.cancel_requested {
                    target.execute_in_context("workflow.cancel",Command{command_id:format!("delegation-cancel:{id}"),target:Some(root.into()),expected_revision:Some(h.record.revision),payload:json!({"plan_revision_id":h.instance.active_plan_revision_id,"control_version":h.instance.control_version,"reason":o["reason"]})},&InvocationContext::operator(Some(destination.into()),field(o,"operator")?.into(),"delegated_cancel"))?;
                }
                return Ok(());
            }
            if h.instance.status == StepExecutionStatus::Completed
                && (o["change_request"].is_object() || o["service_stop"] == true)
            {
                // A concurrent finish remains visible to the original project.
                // Do not grant access to or sign for the stale deliverable.
                let late = json!({"root":root,"revision":h.record.revision,"status":"completed","plan_revision":h.instance.active_plan_revision_id});
                if value["status"] != "cancelled" {
                    ledger::update(
                        &target,
                        &local,
                        "cancelled",
                        json!({"superseded_report":late}),
                    )?;
                }
                ledger::update(source, &out, "cancelled", json!({"superseded_report":late}))?;
                return Ok(());
            }
            require(
                h.instance.status == StepExecutionStatus::Cancelled,
                "目标已完成，需核对已生效操作",
            )?;
            if !target.workflow_controller_stopped(root)? {
                return Ok(());
            }
        }
        if value["status"] != "cancelled" {
            ledger::update(&target, &local, "cancelled", json!({}))?;
        }
        ledger::update(source, &out, "cancelled", json!({}))?;
        return Ok(());
    }
    let entry = ledger::item(
        &target,
        &format!("entry:{}", field(&o["request"], "entry")?),
    )?;
    let protocol = protocol::of(&entry.value["name"]);
    if let Some(p) = protocol
        && !p.before_receive(source, o, &entry)?
    {
        return Ok(());
    }
    let local = ledger::receive(&target, o, &entry, &Uuid::new_v4().to_string())?;
    let value = &local.value;
    // The source side reads the entry's declared trust from its own ticket.
    let patch = json!({"target_owner":value["target_owner"],"entry_version":value["entry_version"],
        "entry_trust":entry.value["trust"]});
    match field(value, "status")? {
        "received" | "rejected" | "cancelled" => {
            ledger::update(source, &out, field(value, "status")?, patch)?;
        }
        "ready" => {
            if let Some(p) = protocol
                && !p.prepare_receiver(source, &target, value)?
            {
                return Ok(());
            }
            let reserved = begin(w, source, &target, &local, &entry.value)?;
            ledger::update(&target, &local, "starting", reserved)?;
        }
        "starting" => {
            let started = start_reserved(w, &local)?;
            ledger::update(&target, &local, "running", started)?;
        }
        "failed"
            if o["status"] == "running"
                && o["operator_command"].is_object()
                && o["target_root"] == value["target_root"]
                && o["target_owner"] == value["target_owner"] =>
        {
            ledger::update(
                &target,
                &local,
                "running",
                json!({"resumed_by":o["operator_command"]["id"]}),
            )?;
        }
        "running" => {
            if o["status"] == "answer_pending" {
                if WorkflowHeaderFacts::read(source, field(o, "root")?)?
                    .instance
                    .paused
                    || WorkflowHeaderFacts::read(&target, field(value, "target_root")?)?
                        .instance
                        .paused
                {
                    return Ok(());
                }
                match deliver_answer(w, source, &target, &out) {
                    Ok(()) => return Ok(()),
                    Err(e) if e.code == "storage_busy" => return Err(e),
                    Err(e) => {
                        ledger::update(
                            source,
                            &out,
                            "waiting_input",
                            json!({"diagnostic":e.code,"rejected_answer":o["answer"],"answer":null}),
                        )?;
                        return Ok(());
                    }
                }
            }
            let root = field(value, "target_root")?;
            // Told once and withdrawn once: a manager that works again no longer holds it up.
            let held = target.stopped_manager_reason(field(value, "target_owner")?, root)?;
            let note = |mut patch: Value| {
                if let Some(message) = &held {
                    patch["held_up"] = json!({"code":MANAGER_STOPPED,"message":message});
                } else if o["held_up"]["code"] == MANAGER_STOPPED {
                    patch["held_up"] = Value::Null;
                }
                patch
            };
            let mut report = match observe(&target, root, &entry.value["result_ports"]) {
                Err(error) if error.code == "not_found" => {
                    ledger::update(
                        source,
                        &out,
                        "running",
                        note(
                            json!({"target_root":root,"target_owner":value["target_owner"],"planning":true}),
                        ),
                    )?;
                    return Ok(());
                }
                other => other?,
            };
            if report["status"] == "completed"
                && let Some(p) = protocol
            {
                p.attach(w, source, &target, value, &mut report)?;
            }
            let status = match report["status"].as_str() {
                Some("completed") => "reported",
                // A supervisor can retry failed children on the very same
                // root. Keep the observation job through that transition.
                Some("failed") => "blocked",
                Some("cancelled") => "failed",
                _ if report["question"].is_object() => "waiting_input",
                _ => "running",
            };
            let summary = json!({"target_root":root,"target_owner":value["target_owner"],"target_domain":value["target_domain"],"selection":value["selection"],
                "question":report["question"],"diagnostic":(status=="blocked").then_some("target_failed"),"planning":false,"report_digest":configuration_hash(&report),"report":report});
            let next = ledger::update(source, &out, status, note(summary))?;
            // The ticket is already durable. The service observes its own projection
            // again before acting, including after a lost notification or a restart.
            if next.revision != out.revision {
                let _ = crate::services::delegation_updated(w, &next.value);
            }
        }
        _ => {}
    }
    Ok(())
}

// Only this specific condition is recoverable. In particular, a generic
// "blocked" error may indicate an actual withdrawal or cancellation.
pub(crate) fn when_source_ready<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Err(e) if e.code == protocol::SOURCE_RECOVERY => Ok(None),
        other => other.map(Some),
    }
}

pub(crate) fn deliver_pending(w: &Workspace, source: &Engine) -> Result<()> {
    for job in ledger::list(source, "job:")? {
        let Some(id) = job.value.as_str() else {
            continue;
        };
        let pass = || when_source_ready(advance(w, source, id)).map(drop);
        if let Err(error) = w.delegations.unless_settled(w, source, id, pass) {
            if error.retryable_conflict() {
                continue;
            }
            let row = ledger::item(source, &format!("out:{id}"))?;
            if !matches!(
                row.value["status"].as_str(),
                Some(
                    "cancelling"
                        | "answer_pending"
                        | "reported"
                        | "accepted"
                        | "failed"
                        | "rejected"
                        | "cancelled"
                        | "expired"
                )
            ) {
                ledger::update(
                    source,
                    &row,
                    "blocked",
                    json!({"diagnostic":error.code,"diagnostic_message":error.message}),
                )?;
            }
        }
    }
    Ok(())
}
