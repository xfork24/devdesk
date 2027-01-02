//! Scoped pilot and release facts in the same ledger as service submissions.
//! Only publication mappings are changed. Grants of clients never leave this
//! ledger and are never copied, prolonged or recreated by a release or a
//! rollback; the platform's own first-order grant lives in `pilot_run.rs`.
//!
//! The first order counts by who submits it: the signed pilot identity, through
//! the local workbench or from outside. The channel has no deadline. It closes
//! when the first order is done or the release is withdrawn.
use super::*;
use std::collections::BTreeMap;
use store::{db_error, decode};

fn grant_owner(scope: &str, identity: &Value) -> Result<String> {
    let source = text(identity, "source")?;
    let subject = text(identity, "subject")?;
    Ok(if let Some(org) = identity["organization"].as_str() {
        hash(&(scope, source, subject, org))
    } else {
        hash(&(scope, source, subject))
    })
}

fn live_grants(tx: &Tx<'_>, scope: &str) -> Result<Vec<(String, Value)>> {
    let mut query=tx.0.prepare("SELECT k,v FROM entries WHERE kind='grant' AND json_extract(v,'$.scope')=? AND json_extract(v,'$.expires_at')>? ORDER BY k").map_err(db_error)?;
    query
        .query_map(rusqlite::params![scope, now()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(db_error)?
        .map(|row| {
            let (key, v) = row.map_err(db_error)?;
            Ok((key, decode(v)?))
        })
        .collect()
}

fn active_requests(tx: &Tx<'_>, key: &str) -> Result<u64> {
    tx.0.query_row("SELECT count(*) FROM requests WHERE scope=? AND status NOT IN ('completed','cancelled','failed')",[key],|row|row.get(0)).map_err(db_error)
}

pub(crate) fn snapshot(w: &Workspace, project: &str) -> Result<Value> {
    let (digest, _, contracts) = w.domain_packages()?.service_catalog(project)?;
    if contracts.is_empty() {
        return Ok(json!([]));
    }
    let db = Ledger::open(w)?;
    let tx = db.read();
    let mut rows = vec![];
    for def in contracts {
        let p = json!({"project_id":project,"service":def["id"],"version":def["version"]});
        let key = scope(&p)?;
        let published = tx.get("published", &key)?.unwrap_or(Value::Null);
        let grants = live_grants(&tx, &key)?;
        let organizations = grants
            .iter()
            .map(|(_, g)| hash(&(&g["organization"], &g["source"])))
            .collect::<std::collections::BTreeSet<_>>();
        rows.push(json!({"service":def["id"],"version":def["version"],"scope":key,"contract":hash(&def),"external":def["internal"]!=true && def["handler"].is_string(),
            "published":published,"visible":published==digest,
            "grant_count":grants.len(),"grants_sha256":hash(&grants),"audiences":organizations}));
    }
    Ok(json!(rows))
}

/// The requests still running per service scope of `baseline`, read now. They
/// are traffic, not configuration, so they are not part of a baseline: a
/// release whose package does not change a service may switch while that
/// service keeps working.
pub(crate) fn in_flight(w: &Workspace, baseline: &Value) -> Result<BTreeMap<String, u64>> {
    let db = Ledger::open(w)?;
    let tx = db.read();
    let mut out = BTreeMap::new();
    for item in baseline["impacts"].as_array().into_iter().flatten() {
        for s in item["services"].as_array().into_iter().flatten() {
            let key = text(s, "scope")?;
            out.insert(key.to_owned(), active_requests(&tx, key)?);
        }
    }
    Ok(out)
}

/// The services `baseline` lists that must have no request in flight before a
/// switch: all but the `steady` ones (`id:version`), which the new package
/// leaves exactly as they are.
fn unsettled(baseline: &Value, in_flight: &BTreeMap<String, u64>, steady: &Value) -> Vec<String> {
    let steady: Vec<&str> = steady
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut out = Vec::new();
    for item in baseline["impacts"].as_array().into_iter().flatten() {
        for s in item["services"].as_array().into_iter().flatten() {
            let key = format!(
                "{}:{}",
                s["service"].as_str().unwrap_or_default(),
                s["version"]
            );
            let running = s["scope"]
                .as_str()
                .and_then(|scope| in_flight.get(scope))
                .copied()
                .unwrap_or(0);
            if running > 0 && !steady.contains(&key.as_str()) {
                out.push(key);
            }
        }
    }
    out
}

/// Whether every service the switch changes has finished its requests.
pub(crate) fn drained(w: &Workspace, baseline: &Value, steady: &Value) -> Result<bool> {
    Ok(unsettled(baseline, &in_flight(w, baseline)?, steady).is_empty())
}

pub(crate) fn preflight(
    baseline: &Value,
    plan: &Value,
    in_flight: &BTreeMap<String, u64>,
    steady: &Value,
) -> Result<()> {
    let identity = &plan["pilot"];
    let audience = hash(&(&identity["organization"], &identity["source"]));
    let unsettled = unsettled(baseline, in_flight, steady);
    require(
        unsettled.is_empty(),
        format!(
            "这些服务会被本次切换替换，仍有在途请求，请先排空：{}",
            unsettled.join("、")
        ),
    )?;
    for item in baseline["impacts"].as_array().into_iter().flatten() {
        require(
            item["project"] == baseline["pilot"],
            "同包还有未授权的项目，不能安全切换",
        )?;
        for s in item["services"].as_array().into_iter().flatten() {
            require(
                s["audiences"]
                    .as_array()
                    .is_some_and(|list| list.iter().all(|v| v == &audience)),
                "同包还有其他客户的授权，不能按本次范围切换",
            )?;
        }
    }
    Ok(())
}

pub(crate) fn require_inactive_pilot(w: &Workspace, baseline: &Value, plan: &Value) -> Result<()> {
    let key = scope(&json!({"project_id":text(baseline,"pilot")?,
        "service":plan["service"],"version":plan["version"]}))?;
    Ledger::open(w)?.snapshot(|tx| {
        for kind in ["published", "pilot", "pending_discovery"] {
            require(
                tx.get(kind, &key)?.is_none_or(|v| v.is_null()),
                "回退试点仍有生效的服务映射",
            )?;
        }
        require(
            active_requests(tx, &key)? == 0 && live_grants(tx, &key)?.is_empty(),
            "回退试点仍有在途请求或有效授权",
        )
    })
}

fn pilot_spec(job: &Value) -> Result<(String, Value)> {
    let plan = &job["candidate"]["plan"];
    let mut channel = json!({"project_id":job["project"],"domain":job["candidate"]["domain"],
        "service":plan["service"],"version":plan["version"],"release":job["release_id"],
        "digest":job["installed_digest"],"epoch":job["epoch"],"opened_at":job["opened_at"]});
    let key = scope(&channel)?;
    require(job["opened_at"].is_u64(), "发布缺少试点开放时间")?;
    channel["owner"] = json!(grant_owner(&key, &plan["pilot"])?);
    // A signed `ttl_seconds` stays readable in older contracts. Nobody is
    // hurried by it: waiting for a person has no deadline.
    channel["source"] = plan["pilot"]["source"].clone();
    channel["subject"] = plan["pilot"]["subject"].clone();
    Ok((key, channel))
}

/// The same opened channel. One stored by an earlier Host also kept an expiry
/// and did not name the pilot.
fn same_channel(stored: &Value, channel: &Value) -> bool {
    [
        "project_id",
        "domain",
        "service",
        "version",
        "release",
        "digest",
        "epoch",
        "opened_at",
        "owner",
    ]
    .iter()
    .all(|key| stored[*key] == channel[*key])
}

/// `source` of an operator who works in this Host's own workbench.
pub(crate) const LOCAL_SOURCE: &str = "host";

/// The operator a local pilot is named after: whoever submitted this request in
/// the workbench, otherwise the operator this Host was started for.
fn local_operator(request: &Value) -> String {
    if request["source"] == LOCAL_SOURCE
        && let Some(subject) = request["subject"].as_str()
    {
        return subject.to_owned();
    }
    std::env::var("DEVDESK_OPERATOR_ID").unwrap_or_else(|_| "local-owner".into())
}

/// A pilot who works in the local workbench holds a Host session, not a grant.
fn local_pilot(pilot: &Value) -> bool {
    pilot["source"] == LOCAL_SOURCE && pilot["organization"].is_null()
}

/// Whether the signed pilot may still act: a live requester grant, or the local
/// operator.
fn authorized(tx: &Tx<'_>, key: &str, job: &Value, channel: &Value) -> Result<bool> {
    if local_pilot(&job["candidate"]["plan"]["pilot"]) {
        return Ok(true);
    }
    Ok(live_grants(tx, key)?.iter().any(|(_, grant)| {
        grant["role"] == "requester"
            && grant_owner(key, grant).is_ok_and(|owner| channel["owner"] == owner)
    }))
}

/// Why the pilot written into a definition could never submit the first order
/// of this request, before anyone is asked to sign it.
pub(crate) fn pilot_refusal(
    w: &Workspace,
    request: &str,
    definition: &Value,
) -> Result<Option<String>> {
    let submitted = if std::path::Path::new(&w.global.root())
        .join("domain-services.sqlite3")
        .exists()
    {
        match Ledger::open(w)?.read().load(request) {
            Err(error) if error.code == "permission_denied" => Value::Null,
            other => other?,
        }
    } else {
        Value::Null
    };
    let pilot = &definition["verification"]["pilot"];
    if submitted["source"].is_string()
        && pilot["source"] == submitted["source"]
        && pilot["organization"] == submitted["organization"]
        && approval::independent(&submitted, text(pilot, "subject")?, &Value::Null).is_err()
    {
        return Ok(Some("[S5] 正式首单须指定独立试点人员。网站申请可指定同组织另一账号，本机申请请指定已授权的外部试点账号".to_owned()));
    }
    Ok(pilot_mismatch(&submitted, pilot))
}

/// The one rule on who may place the first order, for the check before a signature and
/// for the gate that applies it.
pub(super) fn pilot_mismatch(request: &Value, pilot: &Value) -> Option<String> {
    if pilot["source"] == LOCAL_SOURCE {
        let operator = local_operator(request);
        return (!pilot["organization"].is_null() || pilot["subject"] != operator).then(|| {
            format!(
                "[S5] 试点人员在本机工作台办理时，verification.pilot 写 source=\"{LOCAL_SOURCE}\"、subject=\"{operator}\"，不写 organization。按当前写法没有人能提交首单"
            )
        });
    }
    (request["source"].is_string()
        && request["source"] != LOCAL_SOURCE
        && (pilot["source"] != request["source"]
            || pilot["organization"] != request["organization"]))
        .then(|| {
            "[S5] verification.pilot 的 source 或 organization 与本次申请的来源不符，首单无法提交"
                .into()
        })
}

pub(crate) fn open(w: &Workspace, job: &Value) -> Result<()> {
    let (key, channel) = pilot_spec(job)?;
    let (digest, epoch, items) = w
        .domain_packages()?
        .service_catalog(text(job, "project")?)?;
    require(
        channel["digest"] == digest
            && channel["epoch"] == epoch
            && items.iter().any(|s| {
                s["id"] == channel["service"]
                    && s["version"] == channel["version"]
                    && s["handler"].is_string()
                    && s["internal"] != true
            }),
        "试点服务和候选身份不符",
    )?;
    if Ledger::open(w)?
        .read()
        .get("pilot_first", text(job, "release_id")?)?
        .is_some()
    {
        return Ok(());
    }
    Ledger::open(w)?.write(|tx| {
        let prior = tx.get("pilot", &key)?.unwrap_or(Value::Null);
        require(
            prior.is_null() || same_channel(&prior, &channel),
            "试点范围已变化",
        )?;
        if prior != channel {
            tx.put("pilot", &key, &channel)?
        }
        Ok(())
    })
}

pub(super) fn pilot(
    tx: &Tx<'_>,
    w: &Workspace,
    a: &Access,
    p: &Value,
    digest: &str,
) -> Result<bool> {
    let Some(channel) = tx.get("pilot", &a.scope)? else {
        return Ok(false);
    };
    if !matching(&channel, a, digest)
        || p["project_id"] != channel["project_id"]
        || p["service"] != channel["service"]
        || p["version"] != channel["version"]
    {
        return Ok(false);
    }
    let packages = w.domain_packages()?;
    Ok(packages.is_release_pilot(
        text(&channel, "domain")?,
        text(&channel, "release")?,
        text(p, "project_id")?,
    )? && packages.service_catalog(text(p, "project_id")?)?.1 == channel["epoch"])
}
fn matching(channel: &Value, a: &Access, digest: &str) -> bool {
    (a.local || a.role == "requester") && channel["owner"] == a.owner && channel["digest"] == digest
}

fn receipt_key(tx: &Tx<'_>, a: &Access, r: &Value, file: Option<&Value>) -> Result<Option<String>> {
    if r["status"] != "completed" || r["owner"] != a.owner {
        return Ok(None);
    }
    let Some(channel) = tx.get("pilot", &a.scope)? else {
        return Ok(None);
    };
    if !matching(&channel, a, text(r, "digest")?) {
        return Ok(None);
    }
    let id = file.map(|f| &f["file_id"]).unwrap_or(&Value::Null);
    let key = hash(&(&channel["release"], &r["id"], id));
    Ok(tx.get("pilot_received", &key)?.is_none().then_some(key))
}

pub(super) fn needs_readback(tx: &Tx<'_>, a: &Access, r: &Value) -> Result<bool> {
    Ok(receipt_key(tx, a, r, None)?.is_some())
}

fn received(tx: &Tx<'_>, a: &Access, r: &Value, file: Option<&Value>) -> Result<()> {
    if let Some(key) = receipt_key(tx, a, r, file)? {
        let id = file.map(|f| &f["file_id"]).unwrap_or(&Value::Null);
        tx.put(
            "pilot_received",
            &key,
            &json!({"owner":a.owner,"request_id":r["id"],"at":now(),
            "file_id":id,"sha256":file.map(|f|&f["reference"]["sha256"]),
            "revision":file.map(|f|&f["reference"]["revision"]),"result":hash(&r["result"])}),
        )?;
    }
    Ok(())
}
pub(super) fn readback(tx: &Tx<'_>, a: &Access, r: &Value) -> Result<()> {
    received(tx, a, r, None)
}
pub(super) fn download(tx: &Tx<'_>, a: &Access, r: &Value, file: &Value) -> Result<()> {
    if file["kind"] == "final" {
        received(tx, a, r, Some(file))
    } else {
        Ok(())
    }
}

fn prior_services(job: &Value) -> impl Iterator<Item = &Value> {
    job["candidate"]["baseline"]["impacts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["project"] == job["project"])
        .flat_map(|p| p["services"].as_array().into_iter().flatten())
}

fn publish(tx: &Tx<'_>, job: &Value, key: &str, channel: &Value) -> Result<()> {
    require(authorized(tx, key, job, channel)?, "首单试点授权已失效")?;
    let grants = live_grants(tx, key)?;
    let identity = &job["candidate"]["plan"]["pilot"];
    for (_, grant) in grants {
        require(
            grant["source"] == identity["source"]
                && grant["organization"] == identity["organization"],
            "首单授权范围已变化",
        )?;
    }
    for old in prior_services(job) {
        let scope = text(old, "scope")?;
        let current = tx.get("published", scope)?.unwrap_or(Value::Null);
        let grants = live_grants(tx, scope)?;
        require(
            current == old["published"]
                && grants.iter().all(|(_, g)| {
                    g["source"] == identity["source"]
                        && g["organization"] == identity["organization"]
                }),
            "已发布服务或授权范围发生变化",
        )?;
        if old["visible"] == true {
            tx.put("published", scope, &job["installed_digest"])?;
        }
    }
    tx.put("published", key, &job["installed_digest"])?;
    tx.put("pending_discovery", key, channel)?;
    tx.put("pilot", key, &Value::Null)
}

// The submission transaction commits this relation with the request. Retried
// request keys are resolved before this hook, while a second key is rejected.
pub(super) fn bind_request(tx: &Tx<'_>, a: &Access, r: &mut Value) -> Result<()> {
    let Some(channel) = tx.get("pilot", &a.scope)?.filter(Value::is_object) else {
        return Ok(());
    };
    let mine = matching(&channel, a, text(r, "digest")?) && channel["owner"] == r["owner"];
    if a.local && !mine {
        return Err(err(
            "permission_denied",
            format!(
                "首单只认已签的试点身份（来源 {}，账号 {}），当前操作员是 {}",
                channel["source"].as_str().unwrap_or("未知"),
                channel["subject"].as_str().unwrap_or("未知"),
                a.subject
            ),
        ));
    }
    require(mine, "试点范围已变化")?;
    let release = text(&channel, "release")?;
    require(
        tx.get("pilot_request", release)?.is_none(),
        "已有试点首单，请按原请求号继续",
    )?;
    r["pilot_release"] = json!(release);
    tx.put("pilot_request", release, &r["id"])
}

// State effects run after submission without the original bearer. Use only
// the durable pilot/request binding, never an identity supplied by the handler.
fn bound_pilot(tx: &Tx<'_>, request: &Value, epoch: u64, digest: &str) -> Result<bool> {
    let Some(release) = request["pilot_release"].as_str() else {
        return Ok(false);
    };
    let key = text(request, "scope")?;
    let Some(channel) = tx.get("pilot", key)? else {
        return Ok(false);
    };
    Ok(channel["release"] == release
        && channel["epoch"] == epoch
        && channel["digest"] == digest
        && ["owner", "project_id", "service", "version", "digest"]
            .iter()
            .all(|k| request[*k] == channel[*k])
        && tx.get("pilot_request", release)?.as_ref() == Some(&request["id"]))
}

pub(super) fn state_pilot(
    w: &Workspace,
    request: &Value,
    domain: &str,
    epoch: u64,
    digest: &str,
) -> Result<bool> {
    let Some(release) = request["pilot_release"].as_str() else {
        return Ok(false);
    };
    if !w
        .domain_packages()?
        .is_release_pilot(domain, release, text(request, "project_id")?)?
    {
        return Ok(false);
    }
    Ledger::open(w)?.snapshot(|tx| bound_pilot(tx, request, epoch, digest))
}

fn linked(tx: &Tx<'_>, key: &str, channel: &Value) -> Result<Option<Value>> {
    let release = text(channel, "release")?;
    let Some(id) = tx.get("pilot_request", release)? else {
        return Ok(None);
    };
    let r = tx.load(id.as_str().ok_or_else(invalid)?)?;
    require(
        r["pilot_release"] == release
            && r["scope"] == key
            && r["digest"] == channel["digest"]
            && r["owner"] == channel["owner"]
            && r["project_id"] == channel["project_id"]
            && r["service"] == channel["service"]
            && r["version"] == channel["version"]
            && r["created_at"].as_u64() >= channel["opened_at"].as_u64(),
        "试点首单身份与授权不符",
    )?;
    Ok(Some(r))
}

pub(crate) fn stop_pilot(w: &Workspace, job: &Value) -> Result<()> {
    if !job["opened_at"].is_u64() {
        return Ok(());
    }
    let (key, channel) = pilot_spec(job)?;
    Ledger::open(w)?.write(|tx| {
        if let Some(mut request) = linked(tx, &key, &channel)? {
            calls::cancel(tx, &mut request, "approved_release", &json!("试点回退"))?;
        }
        Ok(())
    })
}

// Compare the actual first request, not an arbitrary later success. The receipt
// and the publications are committed together, making a post-commit crash safe.
pub(crate) fn first(w: &Workspace, job: &Value) -> Result<Option<Value>> {
    let (key, channel) = pilot_spec(job)?;
    Ledger::open(w)?.write(|tx| verify_first(tx, job, &key, &channel))
}

// Both an isolated trial and the real pilot must preserve every signed
// expectation. Only downloaded, reviewed files may fill additional fields.
pub(crate) fn first_fields(first: &Value, files: &Value) -> Result<serde_json::Map<String, Value>> {
    let mut fields = first["expected"].as_object().ok_or_else(invalid)?.clone();
    if !files.is_null() {
        for (field, digest) in files.as_object().ok_or_else(invalid)? {
            require(
                !fields.contains_key(field) && digest.is_string(),
                "首单动态成品不可覆盖已签预期",
            )?;
            fields.insert(field.clone(), json!({"$sha256":digest}));
        }
    }
    Ok(fields)
}

/// The originals the signed first order uploads, in order: the case's
/// `files` (each names its `sha256`), or the older `file_sha256` list.
fn signed_upload(first: &Value) -> Value {
    match first["files"].as_array() {
        Some(files) => json!(
            files
                .iter()
                .map(|f| f["sha256"].clone())
                .collect::<Vec<_>>()
        ),
        None => first
            .get("file_sha256")
            .cloned()
            .unwrap_or_else(|| json!([])),
    }
}

/// What was answered in the first order, next to what was signed for it, also
/// when a signed answer was never given. A person may answer differently and
/// still reach the signed result: this refuses nothing, the hand-over decides.
fn answers(expected: &Value, decisions: &Value) -> Value {
    let rows = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let (signed, given) = (rows(&expected["responses"]), rows(decisions));
    let answered = given.iter().enumerate().map(|(i, given)| {
        let same = signed.get(i).is_some_and(|row| {
            row["role"] == given["role"]
                && row["action"] == given["action"]
                && given["answer_digest"] == hash(&row["answer"])
        });
        json!({"role":given["role"],"action":given["action"],"equal_to_signed":same})
    });
    let skipped = signed.iter().skip(given.len()).map(|row| {
        json!({"role":row["role"],"action":row["action"],"equal_to_signed":false,"given":false})
    });
    answered.chain(skipped).collect()
}

/// An unasked signed response may be left over only if it contributes no values,
/// as in the SDK trial. Given responses still match in their original order.
fn matches_workbook_answers(sample: &Value, decisions: &Value) -> bool {
    fn has_value(value: &Value) -> bool {
        match value {
            Value::Null => false,
            Value::Bool(value) => *value,
            Value::Number(value) => value.as_f64().is_some_and(|value| value != 0.0),
            Value::String(value) => !value.is_empty(),
            Value::Array(value) => !value.is_empty(),
            Value::Object(value) => !value.is_empty(),
        }
    }

    let given = decisions.as_array().map_or(0, Vec::len);
    answers(sample, decisions).as_array().is_some_and(|rows| {
        rows.iter()
            .take(given)
            .all(|row| row["equal_to_signed"] == true)
    }) && sample["responses"]
        .as_array()
        .into_iter()
        .flatten()
        .skip(given)
        .all(|response| match &response["answer"] {
            Value::Object(values) => !values.values().any(has_value),
            answer => !has_value(answer),
        })
}

/// Resolve a real workbench completion for pre-sign review. The lint and
/// signing gates only read this ledger, and cannot submit a test request.
pub(crate) fn workbook_request(
    workspace: &Workspace,
    engine: &devdesk_core::Engine,
    source: &Value,
    witness: &Value,
    sample: &Value,
    mode: &str,
    field: &str,
) -> Result<MaterialRef> {
    let missing = || {
        err(
            "invalid_params",
            "缺少签前试办回执或成品授权，请由已有授权的步骤补取，或交主管核对授权及服务来源",
        )
    };
    let basis = &source["basis"];
    let project = engine.store.project_id().ok_or_else(missing)?;
    let output = engine
        .describe_material(&project, text(witness, "output_material_id")?)
        .map_err(|_| missing())?;
    let original = engine
        .material_delivery(&output)?
        .ok_or_else(missing)?
        .source;
    let request_id = text(witness, "request_id")?;
    let ledger = Ledger::read_existing(workspace)?.ok_or_else(missing)?;
    let row = ledger.read().load(request_id).map_err(|error| {
        if error.code == "permission_denied" {
            missing()
        } else {
            error
        }
    })?;
    if row["project_id"] != original.project_id {
        return Err(missing());
    }
    let result = &row["result"][field];
    let id = result.get("file_id").unwrap_or(result);
    let file = requests::find(&row, id)
        .map_err(|_| err("invalid_params", "签前试办缺少目标工作簿，请重新绑定"))?;
    require(
        file["kind"] == "final"
            && file["reference"] == json!(original)
            && basis["filename"] == output.name
            && source["sha256"] == output.sha256,
        "签前试办的目标工作簿、授权文件或字节摘要不符，请核对实际文件",
    )?;
    let producer = workspace.project_engine(Some(&original.project_id))?;
    let uploads = row["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["kind"] == "input")
        .map(|f| &f["reference"])
        .collect::<Vec<_>>();
    let matching_uploads = sample["files"].as_array().is_some_and(|files| {
        !files.is_empty()
            && files.len() == uploads.len()
            && files.iter().zip(uploads).all(|(expected, actual)| {
                let pins = || -> Result<_> {
                    let expected_pin =
                        engine.describe_material(&project, text(expected, "material_id")?)?;
                    let actual_pin: MaterialRef =
                        serde_json::from_value(actual.clone()).map_err(|_| invalid())?;
                    require(
                        actual_pin.project_id == original.project_id
                            && !actual_pin.purpose.starts_with("holdout:")
                            && !expected_pin.purpose.starts_with("holdout:")
                            && expected["name"] == actual_pin.name
                            && expected["name"] == expected_pin.name
                            && expected["sha256"] == expected_pin.sha256,
                        "签前试办原件不符",
                    )?;
                    Ok(engine
                        .material_delivery(&expected_pin)?
                        .zip(producer.material_delivery(&actual_pin)?))
                };
                pins().ok().flatten().is_some_and(|(a, b)| a == b)
            })
    });
    require(
        row["source"] == LOCAL_SOURCE
            && row["id"] == row["root_request_id"]
            && row["pilot_release"].is_null()
            && row["status"] == "completed"
            && row["service"] == source["service"]
            && row["version"] == source["version"]
            && row["digest"] == basis["generator"]
            && row["input"] == sample["input"]
            && row["interaction_mode"] == mode
            && matching_uploads
            && matches_workbook_answers(sample, &row["decisions"]),
        "签前试办与项目、服务版本、业务输入、附件顺序或作答不符，请重新绑定",
    )?;
    Ok(output)
}

fn verify_first(tx: &Tx<'_>, job: &Value, key: &str, channel: &Value) -> Result<Option<Value>> {
    let release = text(job, "release_id")?;
    let expected = &job["candidate"]["plan"]["first"];
    if let Some(saved) = tx.get("pilot_first", release)? {
        require(
            saved["digest"] == job["installed_digest"]
                && tx.get("published", key)?.as_ref() == Some(&job["installed_digest"]),
            "交接后发布映射已变化",
        )?;
        return Ok(Some(saved));
    }
    require(
        tx.get("pilot", key)?
            .is_some_and(|stored| same_channel(&stored, channel)),
        "试点凭证未生效",
    )?;
    let Some(r) = linked(tx, key, channel)? else {
        return Ok(None);
    };
    if !terminal(&r) {
        return Ok(None);
    }
    require(
        r["status"] == "completed"
            && r["input"] == expected["input"]
            && expected
                .get("interaction_mode")
                .is_none_or(|mode| mode == &r["interaction_mode"]),
        "试点首单未成功或输入、交互模式与约定不符",
    )?;
    let digests = r["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["kind"] == "input")
        .map(|f| f["reference"]["sha256"].clone())
        .collect::<Vec<_>>();
    require(
        signed_upload(expected) == json!(digests),
        "首单上传原件与约定不一致",
    )?;
    let receipt = |id: &Value| tx.get("pilot_received", &hash(&(release, &r["id"], id)));
    let Some(view) = receipt(&Value::Null)? else {
        return Ok(None);
    };
    require(
        view["result"] == hash(&r["result"]) && view["owner"] == channel["owner"],
        "首单结果取件身份不符",
    )?;
    let mut downloads = vec![];
    let trial = &job["candidate"]["trial"];
    let fields = first_fields(expected, &trial["first_files"])?;
    if let Some(files) = trial["first_files"].as_object() {
        require(
            trial["archive_sha256"] == job["installed_digest"],
            "首单文件试装版本不符",
        )?;
        require(
            files.keys().all(|field| !r["result"][field].is_null()),
            "首单动态成品必须按已审字段交付",
        )?;
    }
    if let Some(sources) = expected["workbook_sources"].as_object() {
        require(
            trial["archive_sha256"] == job["installed_digest"],
            "首单工作簿来源的试装候选与发布版本不符，请重新核对 H2",
        )?;
        for field in sources.keys() {
            require(
                fields.get(field).is_some_and(|v| v["$sha256"].is_string())
                    && !r["result"][field].is_null(),
                format!("首单工作簿 {field} 缺少 H2 摘要或正式结果字段，请补取"),
            )?;
        }
    }
    for (field, value) in &fields {
        if let Some(sha) = value["$sha256"].as_str() {
            let file = r["files"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|f| {
                    f["kind"] == "final"
                        && f["reference"]["sha256"] == sha
                        && (r["result"][field].is_null()
                            || r["result"][field] == f["file_id"]
                            || r["result"][field]["file_id"] == f["file_id"])
                })
                .ok_or_else(|| {
                    err(
                        "invalid_params",
                        format!(
                            "首单工作簿或文件 {field} 的正式取件与约定摘要不符，请核对实际文件"
                        ),
                    )
                })?;
            let Some(download) = receipt(&file["file_id"])? else {
                return Ok(None);
            };
            require(
                download["owner"] == channel["owner"]
                    && download["sha256"] == sha
                    && (expected["workbook_sources"].get(field).is_none()
                        || download["revision"] == file["reference"]["revision"]),
                format!("首单文件 {field} 的正式下载凭证不符，请按当前文件修订重新取件"),
            )?;
            downloads.push(download);
        } else {
            require(
                r["result"].get(field) == Some(value),
                "首单实际结果与签署期望不符",
            )?;
        }
    }
    // The evidence digest stays the signed file's, when the plan signs one.
    let sha = downloads
        .first()
        .map(|row| row["sha256"].clone())
        .unwrap_or_else(|| json!(hash(&r["result"])));
    // Every final file must be collected by the pilot, intact. Only a file
    // the plan signs a digest for is also compared with that digest above;
    // the plan signing only result fields does not make its files unverified.
    for file in r["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["kind"] == "final")
    {
        if downloads.iter().any(|d| d["file_id"] == file["file_id"]) {
            continue;
        }
        let Some(download) = receipt(&file["file_id"])? else {
            return Ok(None);
        };
        require(
            download["owner"] == channel["owner"]
                && download["sha256"] == file["reference"]["sha256"],
            "试点下载凭证不符",
        )?;
        downloads.push(download);
    }
    let mut first = json!({"root":r["id"],"entity":r["id"],"request_id":r["id"],"digest":r["digest"],"service":r["service"],
            "version":r["version"],"received_at":view["at"],"sha256":sha,"result_sha256":view["result"],
            "downloads":downloads,"verified_at":now()});
    first["answers"] = answers(expected, &r["decisions"]);
    if let Some(run) = pilot_run::of(tx, release)?
        && run["request_id"] == r["id"]
    {
        first["executor"] = run["executor"].clone();
    }
    publish(tx, job, key, channel)?;
    tx.put("pilot_first", release, &first)?;
    Ok(Some(first))
}

pub(crate) fn restore(w: &Workspace, job: &Value) -> Result<()> {
    if job["project"].is_null() {
        return Ok(());
    }
    let key = scope(
        &json!({"project_id":job["project"],"service":job["candidate"]["plan"]["service"],
        "version":job["candidate"]["plan"]["version"]}),
    )?;
    Ledger::open(w)?.write(|tx| {
        let mut scopes = std::collections::BTreeMap::new();
        scopes.insert(key.clone(), Value::Null);
        for old in prior_services(job) {
            scopes.insert(text(old, "scope")?.to_string(), old["published"].clone());
        }
        for (key, prior) in scopes {
            if tx.get("published", &key)?.as_ref() == Some(&job["installed_digest"]) {
                tx.put("published", &key, &prior)?;
            }
        }
        for kind in ["pilot", "pending_discovery"] {
            if tx
                .get(kind, &key)?
                .is_some_and(|channel| channel["release"] == job["release_id"])
            {
                tx.put(kind, &key, &Value::Null)?;
            }
        }
        Ok(())
    })
}

// A pilot-only listing is not evidence of discovery after publication.
pub(super) fn discover(tx: &Tx<'_>, a: &Access, digest: &str) -> Result<()> {
    let Some(channel) = tx.get("pending_discovery", &a.scope)? else {
        return Ok(());
    };
    if matching(&channel, a, digest)
        && tx.get("published", &a.scope)?.as_ref() == Some(&json!(digest))
    {
        let release = text(&channel, "release")?;
        if tx.get("discovery", release)?.is_none() {
            tx.put(
                "discovery",
                release,
                &json!({"owner":a.owner,"digest":digest,"at":now()}),
            )?;
        }
    }
    Ok(())
}

pub(crate) fn discovered(w: &Workspace, job: &Value) -> Result<Option<Value>> {
    let (key, channel) = pilot_spec(job)?;
    let release = text(job, "release_id")?;
    Ledger::open(w)?.write(|tx| {
        require(
            tx.get("published", &key)?.as_ref() == Some(&job["installed_digest"]),
            "正式服务未开放",
        )?;
        let Some(proof) = tx.get("discovery", release)? else {
            return Ok(None);
        };
        require(
            proof["owner"] == channel["owner"]
                && proof["digest"] == job["installed_digest"]
                && tx.get("pilot_first", release)?.as_ref() == Some(&job["first"])
                && authorized(tx, &key, job, &channel)?,
            "试点取件、正式目录与授权不一致",
        )?;
        if tx
            .get("pending_discovery", &key)?
            .is_some_and(|stored| same_channel(&stored, &channel))
        {
            tx.put("pending_discovery", &key, &Value::Null)?;
        }
        Ok(Some(proof))
    })
}

#[cfg(test)]
pub(crate) use tests::complete_workbench_workbook;

#[cfg(test)]
#[path = "release_tests.rs"]
mod tests;
