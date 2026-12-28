//! OCR and spreadsheet effects for an isolated deployment. A project shares
//! one reservation ledger across workers. Remote sends are journalled before I/O.
mod gateway;
mod reconcile;
use super::*;
use crate::material_processor::ocr_policy::{BUSY, portable, select_provider};
use base64::{Engine, engine::general_purpose::STANDARD};
use devdesk_adapters::local_ocr;
pub(super) use reconcile::{reconcile, uncertain};

const AUTH: &str = "ocr.policy";
const QUOTA: &str = "ocr.quota";

pub(super) fn initialize(t: &mut Tx, cfg: &Value, control: bool) -> Outcome<()> {
    let current = t.get("meta", AUTH)?;
    if current.is_null() && control {
        let default = json!({"enabled":true,"concurrency":1,"budget_micros":0});
        let policy = cfg.get("ocr").unwrap_or(&default);
        validate(policy)?;
        t.put("meta", AUTH, &json!({"revision":1,"policy":policy}), None)?;
        t.put(
            "meta",
            QUOTA,
            &json!({"reserved_micros":0,"slots":{}}),
            None,
        )?;
    }
    Ok(())
}

pub(super) fn validate(policy: &Value) -> Outcome<()> {
    checked(
        policy.as_object().is_some_and(|o| {
            o.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "enabled" | "concurrency" | "budget_micros" | "selection" | "candidates"
                )
            })
        }) && policy["enabled"].is_boolean()
            && policy["concurrency"]
                .as_u64()
                .is_some_and(|n| (1..=64).contains(&n))
            && policy["budget_micros"].is_u64(),
        "invalid_ocr_policy",
    )?;
    if let Some(candidates) = policy.get("candidates") {
        let items = candidates
            .as_array()
            .filter(|items| (1..=4).contains(&items.len()))
            .ok_or("invalid_ocr_policy")?;
        for row in items {
            checked(
                ((row["deployment"] == "local" && row["kind"] == "local_model")
                    || (matches!(row["deployment"].as_str(), Some("local" | "external"))
                        && matches!(row["kind"].as_str(), Some("ocr_model" | "vision_llm"))))
                    && row.as_object().is_some_and(|fields| {
                        fields.keys().all(|k| {
                            matches!(
                                k.as_str(),
                                "contract"
                                    | "capabilities"
                                    | "deployment"
                                    | "kind"
                                    | "provider"
                                    | "model"
                                    | "revision"
                                    | "region"
                                    | "healthy"
                                    | "available"
                                    | "cost_micros"
                                    | "latency_ms"
                                    | "quality"
                            )
                        })
                    }),
                "unsupported_ocr_provider",
            )?;
        }
    }
    Ok(())
}

/// The control endpoint checks the admin role. Replacement is revision-checked
/// and never clears existing reservations or lifetime project consumption.
pub(super) fn admin(t: &mut Tx, a: &Value, method: &str, p: &Value) -> Outcome<Value> {
    let mut current = t.get("meta", AUTH)?;
    if method == "service.providers.update" {
        checked(current["revision"] == p["expected_revision"], "stale")?;
        validate(&p["policy"])?;
        let rev = current["revision"]
            .as_u64()
            .ok_or("invalid_ocr_policy")?
            .checked_add(1)
            .ok_or("revision_limit")?;
        current = json!({"revision":rev,"policy":p["policy"]});
        t.put("meta", AUTH, &current, None)?;
        let about = json!({"reason":p["reason"],"detail":{"revision":rev,"policy":p["policy"]}});
        audit::note(t, audit::Kind::Provider, "update", a, about)?;
    }
    let quota = t.get("meta", QUOTA)?;
    current["reserved_micros"] = quota["reserved_micros"].clone();
    current["running"] = json!(quota["slots"].as_object().map_or(0, |v| v.len()));
    if let Some(id) = p.get("request_id") {
        let mut binding = t.get("ocr.binding", &hash(&(id, &p["step"])))?;
        if let Some(row) = binding.as_object_mut() {
            row.remove("receipt");
        }
        current["binding"] = binding;
    }
    Ok(current)
}

fn live(t: &mut Tx, r: &Value) -> Outcome<()> {
    let current = t.get("request", text(r, "id")?)?;
    binding::forward(t, &current)?;
    checked(
        current["status"] == "running"
            && current["progress_deadline"]
                .as_u64()
                .is_none_or(|d| d > t.now)
            && ["epoch", "revision", "node", "step"]
                .iter()
                .all(|k| current[*k] == r[*k])
            && current["until"].as_u64().is_some_and(|until| until > t.now),
        "stale",
    )
}

pub(super) fn writes_sheet(op: &str) -> bool {
    matches!(op, "sheet_write" | "workbook")
}

/// Declared material operations must be portable and satisfiable by the
/// deployment. Runtime reservations recheck the live policy and budget.
pub(super) fn preflight(cfg: &Value, b: &ServiceBundle) -> Outcome<()> {
    let contract = b.contract();
    for op in contract["materials"].as_array().into_iter().flatten() {
        match op.as_str() {
            Some(op) if writes_sheet(op) => {}
            Some("recognize") => {
                let default = json!({"enabled":true,"concurrency":1,"budget_micros":0});
                let policy = cfg.get("ocr").unwrap_or(&default);
                validate(policy)?;
                checked(policy["enabled"] == true, "ocr_revoked")?;
                decide(
                    cfg,
                    &json!({"contract":contract,"digest":b.digest()}),
                    policy,
                    1,
                    policy["budget_micros"].as_u64().ok_or("invalid_budget")?,
                )?;
            }
            _ => return Err("unsupported_material".into()),
        }
    }
    Ok(())
}

fn decide(cfg: &Value, r: &Value, policy: &Value, units: u64, budget: u64) -> Outcome<Value> {
    let contract = &r["contract"];
    let named = local_ocr::chosen_engines(contract);
    let offered = devdesk_core::registered_text_recognition();
    let mut registered: Vec<Value> = Vec::new();
    for name in &named {
        if let Some(m) = offered.iter().find(|m| m["extension"] == *name) {
            registered.push(json!({"kind":"local_model","provider":name,"model":m["model"],
                "revision":name.rsplit_once('/').map(|v|v.1),"contract":"ocr/1","capabilities":m["capabilities"],
                "deployment":"local","region":"local","healthy":true,"available":64,"cost_micros":0,"latency_ms":0}));
        } else if matches!(*name, "tesseract" | "apple_vision") {
            registered.push(json!({"kind":name,"provider":name,"model":name,"revision":"1",
                "contract":"ocr/1","capabilities":["image-input"],"deployment":"local","region":"local",
                "healthy":true,"available":64,"cost_micros":0,"latency_ms":0}));
        }
    }
    let mut candidates = policy["candidates"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| registered.clone());
    let default = json!({"contract":"ocr/1","capabilities":["image-input"],"regions":["local"]});
    let signed = contract.get("recognition");
    let requirements = policy.get("selection").or(signed).unwrap_or(&default);
    for c in &mut candidates {
        let permitted = if matches!(c["kind"].as_str(), Some("ocr_model" | "vision_llm")) {
            gateway::grant(cfg, r, c).is_ok()
        } else {
            registered.iter().any(|m| {
                [
                    "provider",
                    "model",
                    "revision",
                    "kind",
                    "capabilities",
                    "deployment",
                ]
                .iter()
                .all(|k| m[*k] == c[*k])
            })
        };
        c["authorized"] = json!(
            permitted
                && signed.is_none_or(|req| {
                    match select_provider(req, std::slice::from_ref(c), budget, units) {
                        Ok(_) => true,
                        Err(e) => e.code == BUSY,
                    }
                })
        );
    }
    let mut decision =
        select_provider(requirements, &candidates, budget, units).map_err(|e| e.code)?;
    // Preserve legacy order when no pool overrides are configured. A policy
    // only narrows the signed engine set; it cannot silently introduce one.
    if signed.is_none() && policy.get("selection").is_none() && policy.get("candidates").is_none() {
        decision["engines"] = json!(named);
    } else {
        decision["engines"] = json!([decision["provider"]]);
    }
    let i = decision["index"].as_u64().ok_or("invalid_provider")? as usize;
    if matches!(
        candidates[i]["kind"].as_str(),
        Some("ocr_model" | "vision_llm")
    ) {
        decision["connection_digest"] = json!(gateway::grant(cfg, r, &candidates[i])?);
    }
    decision["capacity"] = candidates[i]["available"].clone();
    Ok(decision)
}

fn reserve(
    cfg: &Value,
    t: &mut Tx,
    r: &Value,
    key: &str,
    params: &str,
    units: u64,
) -> Outcome<Value> {
    live(t, r)?;
    checked(!uncertain(t, r)?, "ocr_needs_reconciliation")?;
    let auth = t.get("meta", AUTH)?;
    let policy = &auth["policy"];
    checked(policy["enabled"] == true, "ocr_revoked")?;
    let mut quota = t.get("meta", QUOTA)?;
    let max = policy["budget_micros"]
        .as_u64()
        .ok_or("invalid_ocr_policy")?;
    let used = quota["reserved_micros"].as_u64().ok_or("invalid_quota")?;
    let mut decision = t.get("ocr.binding", key)?;
    if decision.is_null() {
        decision = decide(
            cfg,
            r,
            policy,
            units,
            max.checked_sub(used).ok_or("budget_exceeded")?,
        )?;
        if decision["connection_digest"].is_string() {
            let provider = text(&decision, "provider")?;
            let connection = &cfg["ocr_connections"][provider];
            let pages = r["intent"]["effect"]["materials"]
                .as_array()
                .ok_or("invalid_files")?
                .len() as u64;
            checked((1..=4096).contains(&units) && pages > 0, "invalid_batch")?;
            decision["batch_id"] = json!(key);
            decision["pages"] = json!(pages);
            decision["regions"] = json!(units / pages);
            decision["cost_micros"] = connection["cost_micros"].clone();
            decision["receipt_public_key"] = connection["receipt_public_key"].clone();
        }
        decision["params_digest"] = json!(params);
        decision["revision_id"] = auth["revision"].clone();
        let price = decision["estimated_micros"]
            .as_u64()
            .ok_or("invalid_price")?;
        coordination::capacity(t, cfg, "micros", price)?;
        quota["reserved_micros"] = json!(
            used.checked_add(price)
                .filter(|v| *v <= max)
                .ok_or("budget_exceeded")?
        );
        decision["request_id"] = r["id"].clone();
        t.put("ocr.binding", key, &decision, None)?;
    } else {
        checked(decision["params_digest"] == params, "idempotency_conflict")?;
        checked(decision["revision_id"] == auth["revision"], "ocr_revoked")?;
        if decision.get("receipt").is_some() {
            return Ok(decision);
        }
        checked(decision["sent"] != true, "ocr_needs_reconciliation")?;
        // A worker takeover can replay only the originally selected engine.
        let actual = decide(
            cfg,
            r,
            policy,
            units,
            decision["estimated_micros"]
                .as_u64()
                .ok_or("invalid_price")?,
        )?;
        checked(
            [
                "provider",
                "model",
                "revision",
                "engines",
                "connection_digest",
            ]
            .iter()
            .all(|k| actual[*k] == decision[*k]),
            "provider_changed",
        )?;
    }
    let slots = quota["slots"].as_object_mut().ok_or("invalid_quota")?;
    let mut stale = Vec::new();
    for (owner, slot) in slots.iter() {
        // An expired lease cannot recall a running SDK subprocess. Reserve
        // its capacity up to the bounded batch deadline unless the owner
        // has explicitly reported completion.
        if slot["in_flight_until"].as_u64().is_some_and(|v| v > t.now) {
            continue;
        }
        let request = t.peek("request", text(slot, "request_id")?)?;
        if request["status"] != "running"
            || request["epoch"] != slot["epoch"]
            || request["until"].as_u64().is_none_or(|n| n <= t.now)
        {
            stale.push(owner.clone());
        }
    }
    for owner in stale {
        slots.remove(&owner);
    }
    let active = slots
        .values()
        .filter(|v| v["provider"] == decision["provider"])
        .count() as u64;
    checked(
        !slots.contains_key(key)
            && active < decision["capacity"].as_u64().ok_or("invalid_quota")?
            && (slots.len() as u64) < policy["concurrency"].as_u64().ok_or("invalid_quota")?,
        BUSY,
    )?;
    slots.insert(
        key.into(),
        json!({"request_id":r["id"],"epoch":r["epoch"],"provider":decision["provider"]}),
    );
    t.put("meta", QUOTA, &quota, None)?;
    Ok(decision)
}

fn input_files(c: &Cluster, r: &Value, effect: &Value) -> Outcome<Vec<Value>> {
    let files = r["files"].as_array().ok_or("invalid_files")?;
    let ids = effect["materials"]
        .as_array()
        .filter(|ids| !ids.is_empty() && ids.len() <= files.len())
        .ok_or("invalid_files")?;
    let mut result = Vec::new();
    let mut size = 0u64;
    let mut unique = std::collections::BTreeSet::new();
    for id in ids {
        checked(
            unique.insert(id.as_str().ok_or("invalid_file")?),
            "invalid_file",
        )?;
        let f = files
            .iter()
            .find(|f| f["kind"] == "input" && f["file_id"] == *id)
            .ok_or("denied")?;
        let mut file = kernel::exposed(f);
        let expected = file["size"].as_u64().ok_or("invalid_file")?;
        size = size
            .checked_add(expected)
            .filter(|v| *v <= 64 * 1024 * 1024)
            .ok_or("material_limit")?;
        let bytes = c.read_object(text(&file, "sha256")?)?;
        checked(bytes.len() as u64 == expected, "object_corrupt")?;
        file["content_base64"] = json!(STANDARD.encode(bytes));
        result.push(file);
    }
    Ok(result)
}

fn output(
    c: &Cluster,
    r: &Value,
    effect: &Value,
    pending: &mut Option<object_generation::Stage>,
) -> Outcome<Value> {
    let mut result = portable(effect, &Value::Null, &[], |_| {
        c.db.read(|t| live(t, r))
            .map_err(|code| devdesk_domain::err(&code, "任务租约失效"))
    })
    .map_err(|e| e.code)?;
    let output = &mut result["output"];
    let data = output["content_base64"].take();
    let bytes = STANDARD
        .decode(data.as_str().ok_or("invalid_output")?)
        .map_err(|_| "invalid_output")?;
    let stage = c.stage(&bytes)?;
    let digest = &stage.digest;
    checked(output["sha256"] == *digest, "object_corrupt")?;
    let id = hash(&(&r["id"], &r["step"], &digest));
    output
        .as_object_mut()
        .ok_or("invalid_output")?
        .remove("content_base64");
    output["material_id"] = json!(id);
    output["file_id"] = json!(id);
    output["purpose"] = json!("result");
    output["project_id"] = r["project_id"].clone();
    *pending = Some(stage);
    Ok(result)
}

pub(super) fn perform(
    c: &Cluster,
    lease: &lease::Lease,
    r: &Value,
    effect: &Value,
    pending: &mut Option<object_generation::Stage>,
) -> Outcome<Value> {
    let op = text(effect, "operation")?;
    checked(
        r["contract"]["materials"]
            .as_array()
            .is_some_and(|ops| ops.iter().any(|k| k == op))
            && effect.get("ocr").is_none(),
        "denied",
    )?;
    if writes_sheet(op) {
        return output(c, r, effect, pending);
    }
    checked(op == "recognize", "unsupported_operation")?;
    let key = hash(&(&r["id"], &r["step"]));
    let params = hash(&(&r["digest"], &r["files"], effect));
    let pages = effect["materials"].as_array().ok_or("invalid_files")?.len() as u64;
    let units = pages
        .checked_mul(effect["regions"].as_array().map_or(1, Vec::len) as u64)
        .ok_or("material_limit")?;
    let binding =
        c.db.shared(|t| reserve(&c.cfg, t, r, &key, &params, units))?;
    if let Some(receipt) = binding.get("receipt") {
        return Ok(receipt.clone());
    }
    let metered = binding["connection_digest"].is_string();
    let run = input_files(c, r, effect).and_then(|files| {
        let profile = gateway::profile(&c.cfg, r, &binding, effect, &files)?;
        portable(effect, &profile, &files, |timeout| {
            c.db.shared(|t| before_batch(c, t, r, &key, &binding, timeout))
                .map(|()| lease.paid(metered))
                .map_err(coded)
        })
        .map_err(|e| e.code)
    });
    let ended = lease.insist(c, |t| after_batches(t, r, &key, &binding, &run));
    lease.paid(false);
    ended?
}

/// Each batch discloses another set of crops and may take minutes: check the authority again,
/// journal the paid request, and count the finished batches as progress of the step.
fn before_batch(
    c: &Cluster,
    t: &mut Tx,
    r: &Value,
    key: &str,
    binding: &Value,
    timeout: Duration,
) -> Outcome<()> {
    live(t, r)?;
    admission::recheck(c, r, t.now)?;
    let limit = timeout.as_millis() as u64 + 5000;
    coordination::advanced(t, r, limit)?;
    let auth = t.get("meta", AUTH)?;
    checked(
        auth["revision"] == binding["revision_id"] && auth["policy"]["enabled"] == true,
        "ocr_revoked",
    )?;
    let mut quota = t.get("meta", QUOTA)?;
    checked(quota["slots"][key]["epoch"] == r["epoch"], "stale")?;
    if binding["connection_digest"].is_string() {
        let mut sent = t.get("ocr.binding", key)?;
        sent["sent"] = json!(true);
        sent["state"] = json!("awaiting_receipt");
        t.put("ocr.binding", key, &sent, None)?;
    }
    quota["slots"][key]["in_flight_until"] = json!(t.now + limit);
    t.put("meta", QUOTA, &quota, None)
}

/// Frees the slot of this attempt and keeps its receipt. A stale worker may neither free its
/// successor's slot nor replace a receipt, but a paid result it received late is still saved:
/// the next owner of the same step uses it instead of asking a person whether it was charged.
fn after_batches(
    t: &mut Tx,
    r: &Value,
    key: &str,
    binding: &Value,
    run: &Outcome<Value>,
) -> Outcome<Outcome<Value>> {
    let owner = live(t, r);
    let mut quota = t.get("meta", QUOTA)?;
    if quota["slots"][key]["epoch"] == r["epoch"] {
        quota["slots"]
            .as_object_mut()
            .ok_or("invalid_quota")?
            .remove(key);
        t.put("meta", QUOTA, &quota, None)?;
    }
    let mut saved = t.get("ocr.binding", key)?;
    if let Some(receipt) = saved.get("receipt") {
        return Ok(Ok(receipt.clone()));
    }
    checked(saved["settlement"].is_null(), "stale")?;
    let metered = binding["connection_digest"].is_string();
    let mut receipt = match run {
        Err(_) if saved["sent"] == true => return Ok(Err("ocr_needs_reconciliation".into())),
        Err(code) => return Ok(Err(code.clone())),
        Ok(receipt) => receipt.clone(),
    };
    // A late body cannot authorize another step or replace the signed
    // reconciliation the operator now owes the cancelling request.
    if metered && owner.is_err() && t.get("request", text(r, "id")?)?["status"] == "cancelling" {
        return Ok(owner.map(|()| Value::Null));
    }
    let mut done = binding.clone();
    if metered {
        done["sent"] = json!(true);
        done["state"] = json!("acknowledged");
    } else if owner.is_err() {
        return Ok(owner.map(|()| Value::Null));
    }
    checked(
        saved["params_digest"] == binding["params_digest"]
            && saved["revision_id"] == binding["revision_id"],
        "stale",
    )?;
    receipt["binding"] = done.clone();
    done["receipt"] = receipt.clone();
    saved = done;
    t.put("ocr.binding", key, &saved, None)?;
    Ok(owner.map(|()| receipt))
}
