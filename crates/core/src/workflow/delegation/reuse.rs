//! 跨根复用：新根把早先已完整交付的委托成果作为自己的已回报票接过来，不再向接收方发件。
//! 设计见 docs/plans/domain-onboarding-orchestration/DELEGATION-REUSE.md。
//!
//! 复用只搬运“已签收、可校验”的产物；签署不转移：新票的 `source_basis` 取新根自己的已签依据，
//! 旧依据只作为 `reuse.original_basis` 留档。判定函数不做 I/O，外部事实（制品摘要、远端已发布修订）
//! 由 Host 在事务之前只读取得，经 `evidence` 传入。
use super::*;

/// `data.reuse_of`：调用方指名的旧票及其回报摘要。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Asked {
    pub id: String,
    pub report_digest: String,
}

fn digest_like(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn refuse(ok: bool, reason: impl Into<String>) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(err("reuse_refused", reason.into()))
    }
}

/// 请求是否要求复用。`reuse_of` 存在但形状不对按拒绝处理，不当作普通发件。
pub(crate) fn asked(spec: &Offer) -> Result<Option<Asked>> {
    let Some(raw) = spec.data.get("reuse_of") else {
        return Ok(None);
    };
    let field = |name: &str| raw[name].as_str().filter(|v| digest_like(v));
    let (Some(id), Some(report_digest), true) = (
        field("delegation_id"),
        field("report_digest"),
        raw.as_object().is_some_and(|o| o.len() == 2),
    ) else {
        return Err(err(
            "reuse_refused",
            "data.reuse_of 只能含 64 位十六进制的 delegation_id 与 report_digest",
        ));
    };
    Ok(Some(Asked {
        id: id.to_owned(),
        report_digest: report_digest.to_owned(),
    }))
}

/// 签署依据中可以跨根比较的部分。`confirmation_id`、`output_id`、授权摘要属于各自的根，不比较；
/// 契约里只随基线推进的 `baseline_commit`、`facts` 也不参与（新根在合入之后签署，基线必然不同）。
pub(crate) fn portable_basis(basis: &Value) -> Value {
    if basis["contract"].is_object() {
        let mut contract = basis["contract"].clone();
        if let Some(fields) = contract.as_object_mut() {
            fields.remove("baseline_commit");
            fields.remove("facts");
        }
        json!({"contract":contract,"public_blueprint":basis["public_blueprint"],"extension":basis["extension"]})
    } else {
        json!({"digest":basis["digest"],"extension":basis["extension"]})
    }
}

/// 判定所需的全部事实。读取由调用方完成，判定本身是纯函数。
pub(crate) struct Facts<'a> {
    pub project: &'a str,
    pub new_root: &'a str,
    pub spec: &'a Offer,
    pub asked: &'a Asked,
    pub old: &'a Value,
    /// 旧根的委托索引（`root:{旧根}`）。
    pub old_index: &'a Value,
    pub old_root_live: bool,
    /// 旧票上已有占用时，占用根是否仍存活。
    pub claimant_live: Option<bool>,
    /// 新根当前的已签依据。
    pub basis: &'a Value,
    /// Host 只读取得的外部事实；`None` 只做无外部依赖的预判（候选列表）。
    pub evidence: Option<&'a Value>,
}

pub(crate) fn check_reusable(f: &Facts<'_>) -> Result<()> {
    let old = f.old;
    let report = &old["report"];
    let request = &old["request"];
    let package = &report["package"];
    refuse(
        old["id"] == f.asked.id.as_str()
            && old["report_digest"] == f.asked.report_digest.as_str()
            && old["report_digest"] == configuration_hash(report),
        "旧委托的回报摘要与所引用的不一致",
    )?;
    refuse(
        matches!(old["status"].as_str(), Some("reported" | "accepted"))
            && report["status"] == "completed",
        format!(
            "旧委托状态为 {}，只有已回报或已签收且回报完成的委托可以复用",
            old["status"].as_str().unwrap_or("未知")
        ),
    )?;
    refuse(
        old["source"] == f.project && old["root"] != f.new_root && old["reuse"].is_null(),
        "旧委托不属于本项目、就是本根自己的委托，或本身就是复用得来的票",
    )?;
    refuse(
        request["destination"] == f.spec.destination
            && request["entry"] == f.spec.entry
            && request["request_key"] == f.spec.request_key
            && request["revision"] == f.spec.revision,
        "目的项目、入口、请求键或修订与旧委托不同，不是同一项业务",
    )?;
    let latest = &f.old_index["latest_by_key"][&f.spec.request_key];
    refuse(
        latest["id"] == f.asked.id.as_str(),
        "旧委托已被后继修订或修复取代，不是该请求键的最新成果",
    )?;
    refuse(
        old["source_basis"].is_object()
            && portable_basis(&old["source_basis"]) == portable_basis(f.basis),
        "新根已签的契约与旧委托所依据的不一致，成果不能转用于不同的已签内容",
    )?;
    refuse(
        !f.old_root_live,
        "原发件根仍在进行或暂停，请先取消原根，使一份成果只由一个存活根持有",
    )?;
    refuse(
        f.claimant_live != Some(true),
        "该成果已被另一个存活的根占用",
    )?;
    refuse(
        package["commit"].as_str().is_some_and(|c| {
            matches!(c.len(), 40 | 64) && c.bytes().all(|b| b.is_ascii_hexdigit())
        }) && package["archive_sha256"].as_str().is_some_and(digest_like)
            && package["archive_sha256"] == package["archive"]["sha256"]
            && package["request_revision"] == request["revision"]
            && old["target_root"].as_str().is_some_and(|r| !r.is_empty())
            && report["root"] == old["target_root"],
        "旧回报缺少完整的合入提交、制品摘要或接收方交付凭证",
    )?;
    if let Some(evidence) = f.evidence {
        evidence_matches_report(evidence, package)?;
    }
    Ok(())
}

/// Host 取得的外部事实必须说的正是旧回报里的那份提交与制品。
pub(crate) fn evidence_matches_report(evidence: &Value, package: &Value) -> Result<()> {
    refuse(
        evidence["commit"] == package["commit"]
            && evidence["archive_sha256"] == package["archive_sha256"],
        "核验所见的提交或制品摘要与旧回报不符",
    )?;
    refuse(
        evidence["published"]["contains"] == true,
        "目标项目远端主干上找不到该合入提交",
    )
}

fn live(facts: &WorkflowHeaderFacts) -> bool {
    !matches!(
        facts.instance.status,
        StepExecutionStatus::Completed
            | StepExecutionStatus::Failed
            | StepExecutionStatus::Cancelled
            | StepExecutionStatus::Skipped
    )
}

/// 旧票、旧根索引与占用者的存活状态，以及需要钉住的版本。
pub(crate) struct Prior {
    pub row: ExtensionRecord,
    pub old: Value,
    pub index: Value,
    pub old_root_live: bool,
    pub claimant_live: Option<bool>,
    pub guards: Vec<ResourceVersion>,
}

pub(crate) fn read_prior(engine: &Engine, asked: &Asked) -> Result<Prior> {
    let row = item(engine, &format!("out:{}", asked.id))
        .map_err(|_| err("reuse_refused", "找不到所引用的旧委托"))?;
    let old = row.value.clone();
    let old_root = old["root"]
        .as_str()
        .ok_or_else(|| err("reuse_refused", "旧委托缺少发件根"))?;
    let rows = engine
        .store
        .read_resources(&[key(&row.key), key(&format!("root:{old_root}"))])?;
    let header = WorkflowHeaderFacts::read(engine, old_root)
        .map_err(|_| err("reuse_refused", "原发件根不可读取"))?;
    let mut guards = vec![
        version(&rows[0]),
        version(&rows[1]),
        version(&header.header),
    ];
    let claimant_live = match old["reuse_claim"]["root"].as_str() {
        Some(root) => {
            let claimant = WorkflowHeaderFacts::read(engine, root)
                .map_err(|_| err("reuse_refused", "占用该成果的根不可读取"))?;
            guards.push(version(&claimant.header));
            Some(live(&claimant))
        }
        None => None,
    };
    Ok(Prior {
        row,
        old,
        index: value(&rows[1]),
        old_root_live: live(&header),
        claimant_live,
        guards,
    })
}

/// 新根里的已回报票。请求、回报与摘要原样取自旧票，签署依据换成新根自己的。
pub(crate) fn reused_ticket(
    base: Value,
    prior: &Prior,
    basis: &Value,
    evidence: &Value,
    at: u64,
) -> Value {
    let old = &prior.old;
    let mut ticket = base;
    for field in [
        "request",
        "report",
        "report_digest",
        "target_root",
        "target_owner",
        "entry_version",
        "entry_trust",
    ] {
        ticket[field] = old[field].clone();
    }
    ticket["status"] = json!("reported");
    ticket["events"] = json!([{"status":"reported","at":at,"reused":true}]);
    ticket["source_basis"] = basis.clone();
    ticket["reuse"] = json!({"of":old["id"],"of_root":old["root"],"of_revision":prior.row.revision,
        "report_digest":old["report_digest"],"original_basis":old["source_basis"],
        "evidence":evidence,"verified_at":at});
    ticket
}

/// 旧票只追加占用记录；其请求、回报、摘要、依据与状态保持原样。
pub(crate) fn claimed(old: &Value, new_id: &str, new_root: &str, at: u64) -> Value {
    let mut next = old.clone();
    if old["reuse_claim"].is_object() {
        let mut history = old["reuse_history"].as_array().cloned().unwrap_or_default();
        history.push(old["reuse_claim"].clone());
        next["reuse_history"] = json!(history);
    }
    next["reuse_claim"] = json!({"ticket":new_id,"root":new_root,"at":at});
    next
}

/// 本项目里新根可以复用的旧委托摘要。只做无外部依赖的判定；外部核验在真正复用时进行。
/// Agent 只看到摘要，看不到其他根的委托正文。
pub fn candidates(
    engine: &Engine,
    new_root: &str,
    basis: &Value,
    managed_entry: impl Fn(&Value) -> bool,
) -> Result<Vec<Value>> {
    let source = project(engine)?;
    let mut found = Vec::new();
    for row in list(engine, "out:")? {
        let old = &row.value;
        let request = &old["request"];
        let (Some(id), Some(digest)) = (old["id"].as_str(), old["report_digest"].as_str()) else {
            continue;
        };
        if old["root"] == new_root || !managed_entry(&request["entry"]) {
            continue;
        }
        let Ok(spec) = serde_json::from_value::<Offer>(json!({
            "destination":request["destination"],"entry":request["entry"],
            "request_key":request["request_key"],"revision":request["revision"],"data":{}}))
        else {
            continue;
        };
        let asked = Asked {
            id: id.to_owned(),
            report_digest: digest.to_owned(),
        };
        let Ok(prior) = read_prior(engine, &asked) else {
            continue;
        };
        let facts = Facts {
            project: &source,
            new_root,
            spec: &spec,
            asked: &asked,
            old: &prior.old,
            old_index: &prior.index,
            old_root_live: prior.old_root_live,
            claimant_live: prior.claimant_live,
            basis,
            evidence: None,
        };
        if check_reusable(&facts).is_ok() {
            let package = &old["report"]["package"];
            found.push(
                json!({"delegation_id":id,"report_digest":digest,"status":old["status"],
                "destination":spec.destination,"entry":spec.entry,"request_key":spec.request_key,
                "revision":spec.revision,"commit":package["commit"],
                "archive_sha256":package["archive_sha256"]}),
            );
        }
    }
    Ok(found)
}

/// 复用发件：与 `offer` 同一命令身份与指纹公式，因此平台对账与重放照旧适用。
/// `approve` 取新根的已签依据（与普通发件同一道授权）；`verify` 在事务之前只读取得外部事实。
pub fn reuse_offer(
    engine: &Engine,
    request: &PlatformToolRequest,
    approve: impl Fn(&Value) -> Result<Option<OfferBasis>>,
    verify: impl Fn(&Value, &Value) -> Result<Value>,
) -> Result<Value> {
    reuse_with(engine, request, &approve, &verify, true)
}

/// Fixture entry: a test root has no running Agent step to issue the call from. Everything else
/// (authorization closure, checks, single transaction) is exactly the production path.
#[cfg(any(test, feature = "test-fixtures"))]
pub fn reuse_offer_from_idle_step(
    engine: &Engine,
    request: &PlatformToolRequest,
    approve: impl Fn(&Value) -> Result<Option<OfferBasis>>,
    verify: impl Fn(&Value, &Value) -> Result<Value>,
) -> Result<Value> {
    reuse_with(engine, request, &approve, &verify, false)
}

fn reuse_with(
    engine: &Engine,
    request: &PlatformToolRequest,
    approve: &impl Fn(&Value) -> Result<Option<OfferBasis>>,
    verify: &impl Fn(&Value, &Value) -> Result<Value>,
    issuing: bool,
) -> Result<Value> {
    retry_offer(|| {
        let prepared = prepare_reuse(engine, request, approve, verify, issuing)
            .map_err(|e| e.technical_not_applied())?;
        match prepared {
            PreparedOffer::Replay(result) => Ok(result),
            PreparedOffer::Commit(commit) => Ok(engine.store.commit_changes(&commit)?.result),
        }
    })
}

fn prepare_reuse(
    engine: &Engine,
    request: &PlatformToolRequest,
    approve: &impl Fn(&Value) -> Result<Option<OfferBasis>>,
    verify: &impl Fn(&Value, &Value) -> Result<Value>,
    issuing: bool,
) -> Result<PreparedOffer> {
    let source = project(engine)?;
    let spec: Offer = serde_json::from_value(request.arguments.clone())
        .map_err(|e| err("invalid_params", e.to_string()))?;
    let asked = asked(&spec)?.ok_or_else(|| err("invalid_params", "缺少 data.reuse_of"))?;
    let member = WorkflowHeaderFacts::read(engine, &request.instance_id)?;
    let step = member
        .instance
        .steps
        .iter()
        .find(|s| s.id == request.step_execution_id())
        .ok_or_else(|| err("invalid_scope", "委托须绑定原步骤"))?;
    require(
        source == request.project_id
            && member.instance.project_id == source
            && member.instance.owner_id == request.owner_id
            && request.definition.qualified_name == "workflow.delegation.offer",
        "委托项目或执行身份不符",
    )?;
    let root = &member.instance.root_instance_id;
    let parent = WorkflowHeaderFacts::read(engine, root)?;
    let id = order_id(&source, root, &spec);
    let digest = configuration_hash(&(&spec, &member.record.id, &step.id));
    let command_id = format!("offer:{id}");
    // 已提交的复用只回放回执：不再核验，也不再访问远端。
    if let Some(receipt) = engine.store.replay_commit(&command_id, &digest)? {
        return Ok(PreparedOffer::Replay(receipt.result));
    }
    require(
        !parent.instance.paused
            && !parent.instance.cancel_requested
            && (!issuing || step.status == StepExecutionStatus::Running),
        "原工作已不允许委托",
    )?;
    let rows = engine.store.read_resources(&[
        key(&format!("root:{root}")),
        key(&format!("out:{id}")),
        key(&format!("parent:{}", parent.instance.owner_id)),
    ])?;
    let (prior_index, ancestor) = (value(&rows[0]), value(&rows[2]));
    refuse(
        value(&rows[1]).is_null() && prior_index["latest_by_key"][&spec.request_key].is_null(),
        "本根已有同一请求键的委托，复用只能作为该请求键的首张票",
    )?;
    let at = now();
    let mut chain: Vec<String> =
        serde_json::from_value(ancestor["chain"].clone()).unwrap_or_default();
    chain.push(source.clone());
    let remaining = prior_index["remaining"]
        .as_u64()
        .or_else(|| ancestor["remaining"].as_u64())
        .unwrap_or(u64::MAX);
    let expiry = ancestor["deadline"].as_u64().unwrap_or(at + 7 * 86400000);
    let (cost, deadline) = validate(&spec, &chain, remaining, at, expiry)?;
    let base = json!({"id":id,"source_host":"local","target_host":"local","source":source,"root":root,
        "member":member.record.id,"execution":step.id,"node":step.node_id,
        "plan_revision":member.instance.active_plan_revision_id,"owner":member.instance.owner_id,
        "parent":ancestor["id"],"chain":chain,"remaining":cost-1,"deadline":deadline,"digest":digest,
        "created_at":at});
    let mut reads = rows.iter().map(version).collect::<Vec<_>>();
    let basis = approve(&json!({"request":spec}))?
        .ok_or_else(|| err("reuse_refused", "此入口没有已签依据，不能复用"))?;
    reads.extend(basis.guards);
    let prior = read_prior(engine, &asked)?;
    let facts = |evidence| Facts {
        project: &source,
        new_root: root,
        spec: &spec,
        asked: &asked,
        old: &prior.old,
        old_index: &prior.index,
        old_root_live: prior.old_root_live,
        claimant_live: prior.claimant_live,
        basis: &basis.value,
        evidence,
    };
    // 先做无外部依赖的判定，再取外部事实，最后连同外部事实再判一次。
    check_reusable(&facts(None))?;
    let evidence = verify(&prior.old, &basis.value)?;
    check_reusable(&facts(Some(&evidence)))?;
    reads.extend(prior.guards.iter().cloned());
    let ticket = reused_ticket(base, &prior, &basis.value, &evidence, at);
    let mut latest = prior_index["latest_by_key"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    latest.insert(
        spec.request_key.clone(),
        json!({"id":id,"revision":spec.revision,"entry":spec.entry}),
    );
    let mut pending = prior_index["pending"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    pending.push(json!(id));
    reads.push(version(&parent.header));
    if root != &member.record.id {
        reads.push(version(&member.header))
    }
    let step_row = crate::workflow_resources::WorkflowResources::read(
        engine.store.as_ref(),
        &member.record.id,
        &step.id,
    )?;
    if configuration_hash(&step_row.execution) != configuration_hash(step) {
        return Err(err("revision_conflict", "原执行版本发生变化"));
    }
    reads.push(version(&step_row.step));
    let old_row = engine
        .store
        .read_resources(&[key(&prior.row.key)])?
        .remove(0);
    let commit = PreparedChangeSet {
        command_id,
        fingerprint: digest.clone(),
        read_set: ReadSet::new(reads)?,
        changes: vec![
            put(
                &rows[0],
                json!({"pending":pending,"remaining":remaining-cost,"latest_by_key":latest}),
            ),
            put(&rows[1], ticket),
            put(&old_row, claimed(&prior.old, &id, root, at)),
        ],
        result: json!({"delegation_id":id,"digest":digest,"status":"reported","reused_from":asked.id}),
        time: at as i64,
    };
    Ok(PreparedOffer::Commit(Box::new(commit)))
}

#[cfg(test)]
mod tests;
