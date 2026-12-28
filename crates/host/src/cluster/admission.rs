//! A digest identifies bytes, it does not by itself grant execution. Fixed
//! deployments authorize exact artifacts in the protected deployment file.
//! A separate deny-only policy can withdraw authority on running nodes.
use super::*;
use kernel::capability;

pub(super) fn clock() -> u64 {
    devdesk_core::extension_runtime::now()
}
fn member(list: &Value, id: &str) -> bool {
    list.as_array()
        .is_some_and(|values| values.iter().any(|v| v == id))
}

pub(super) fn live_policy(cfg: &Value) -> Outcome<Value> {
    let Some(path) = cfg.get("withdrawals_file") else {
        return Ok(Value::Null);
    };
    let path = path.as_str().ok_or("invalid_withdrawals")?;
    let file = std::fs::File::open(path).map_err(|_| "withdrawals_unavailable")?;
    let meta = file.metadata().map_err(|_| "withdrawals_unavailable")?;
    checked(meta.is_file() && meta.len() <= 65536, "invalid_withdrawals")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        checked(
            meta.permissions().mode() & 0o077 == 0,
            "private_config_required",
        )?;
    }
    let policy: Value = serde_json::from_reader(file).map_err(|_| "invalid_withdrawals")?;
    checked(
        policy["version"] == 1
            && ["digests", "grants", "key_ids"].iter().all(|k| {
                policy
                    .get(*k)
                    .is_none_or(|v| v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
            }),
        "invalid_withdrawals",
    )?;
    Ok(policy)
}

pub(super) fn trust(cfg: &Value, b: &ServiceBundle, policy: &Value) -> Outcome<()> {
    let digest = b.digest();
    checked(
        !member(&policy["digests"], digest) && !member(&cfg["revoked_digests"], digest),
        "release_revoked",
    )?;
    checked(
        cfg.get("trusted_keys").is_none_or(Value::is_array),
        "invalid_release_trust",
    )?;
    let signed = cfg["managed_release"] == true || cfg["trusted_keys"].is_array();
    if signed {
        let mut authority = json!({"trusted_keys":cfg["trusted_keys"]});
        if let Some(keys) = policy["key_ids"].as_array() {
            authority["trusted_keys"]
                .as_array_mut()
                .ok_or("invalid_release_trust")?
                .retain(|k| !keys.contains(&k["key_id"]));
        }
        let verdict = release::verify(&authority, b);
        if verdict.as_ref().is_err_and(|e| e == "untrusted_release") {
            // Signed by a publisher whose key was withdrawn while the service ran.
            let gone = json!({"trusted_keys":cfg["withdrawn_keys"]});
            checked(
                !gone["trusted_keys"].is_array() || release::verify(&gone, b).is_err(),
                "release_revoked",
            )?;
        }
        verdict?;
    }
    if cfg.get("authorized_digests").is_some() || (!signed && cfg["strict_trust"] == true) {
        checked(
            member(&cfg["authorized_digests"], digest),
            "digest_not_authorized",
        )?;
    } else if !signed {
        // Existing fixed deployments already pin each package by digest in
        // a mode-0600 file. The file is supplied by the operator, not L2.
        checked(cfg["packages"][digest].is_string(), "digest_not_authorized")?;
    }
    Ok(())
}

pub(super) fn validate(cfg: &Value, b: &ServiceBundle, at: u64) -> Outcome<Value> {
    let policy = live_policy(cfg)?;
    trust(cfg, b, &policy)?;
    let manifest = b.inventory().map_err(|e| e.message)?;
    let mut target = cfg["capability_snapshot"].clone();
    if manifest["explicit"] == true {
        checked(
            target.is_object() && target.get("deny").is_none_or(Value::is_array),
            "invalid_capability_snapshot",
        )?;
        if let Some(denied) = policy["grants"].as_array() {
            let mut deny = target["deny"].as_array().cloned().unwrap_or_default();
            deny.extend(denied.clone());
            target["deny"] = json!(deny);
        }
        capability::authorize(&manifest, &target, at).map_err(|e| e.message)?;
        for row in manifest["services"]
            .as_object()
            .ok_or("missing_inventory")?
            .values()
        {
            if row["service"] != manifest["service"] {
                checked(
                    cfg["internal_services"][text(row, "service")?]["version"] == row["version"]
                        && cfg["dependencies"][text(row, "service")?].is_null(),
                    "nested_denied",
                )?;
            }
        }
        let d = capability::declaration(b.contract());
        if let Some(ops) = d["effects"].as_array() {
            checked(
                !ops.iter().any(|op| op == "answer"),
                "unsupported_cluster_effect",
            )?;
        }
        for (op, spec) in d["provider_requirements"].as_object().into_iter().flatten() {
            match op.as_str() {
                "agent" => checked(
                    spec["contract"] == "agent/1"
                        && d["roles"].as_array().is_some_and(|a| !a.is_empty()),
                    "invalid_agent_contract",
                )?,
                "ocr" => checked(
                    spec["contract"] == "ocr/1" && b.contract()["recognition"] == *spec,
                    "invalid_ocr_contract",
                )?,
                _ => return Err("unsupported_provider".into()),
            }
        }
        material::preflight(cfg, b)?;
        for skill in d["skills"].as_array().into_iter().flatten() {
            let key = skill.as_str().ok_or("invalid_skill")?;
            let item = release::improvement::skill(cfg, &json!({"bindings":{"skill":key}}))?
                .ok_or("invalid_skill")?;
            checked(
                member(&d["roles"], text(&item, "role")?),
                "skill_scope_mismatch",
            )?;
        }
        for (service, version) in d["external_services"].as_object().into_iter().flatten() {
            checked(
                version.is_u64()
                    && cfg["dependencies"][service]["version"] == *version
                    && b.contract()["dependencies"].as_array().is_some_and(|deps| {
                        deps.iter()
                            .any(|dep| dep["service"] == *service && dep["version"] == *version)
                    }),
                "external_dependency_denied",
            )?;
        }
        for role in d["roles"].as_array().into_iter().flatten() {
            let role = role.as_str().ok_or("invalid_role")?;
            agent_provider::preflight(cfg, b.contract(), role, at)?;
            capability::agent(b.contract(), role, &cfg["agents"][role]).map_err(|e| e.message)?;
        }
    } else {
        checked(
            target.is_null()
                && cfg["require_execution_v1"] != true
                && cfg["dependencies"].as_object().is_none_or(|d| d.is_empty()),
            "explicit_allowlist_required",
        )?;
    }
    Ok(manifest)
}
pub(super) fn recheck(c: &Cluster, r: &Value, at: u64) -> Outcome<()> {
    let bundle = c.bundle(text(r, "digest")?).ok_or("missing_package")?;
    let inventory = validate(&c.rules(), &bundle, at)?;
    if let Some(pin) = r.get("dependencies_digest") {
        checked(pin == &hash(&inventory), "incompatible_dependencies")?;
    }
    checked(
        r["deadline"].as_u64().is_none_or(|t| t > at),
        "deadline_exceeded",
    )
}
pub(super) fn preflight(args: &[String]) -> Outcome<()> {
    let arg = |name: &str| {
        args.windows(2)
            .find(|w| w[0] == name)
            .map(|w| w[1].as_str())
            .ok_or("missing_preflight_argument")
    };
    if args.iter().any(|x| x == "--config") {
        return check::command(args);
    }
    if args.iter().any(|x| x == "--replay") {
        let raw = std::fs::read(arg("--replay")?).map_err(|_| "checkpoint_io")?;
        let row: Value = serde_json::from_slice(&raw).map_err(|_| "invalid_checkpoint")?;
        let verdict =
            kernel::decision::replay(&row, &row["receipt"], &row["interaction"], &row["files"])
                .map_err(|e| e.code)?;
        println!(
            "{}",
            json!({"verdict":verdict,"step":row["step"],"request_id":row["id"]})
        );
        return Ok(());
    }
    let bytes = std::fs::read(arg("--zip")?).map_err(|_| "package_io")?;
    let cfg: Value =
        serde_json::from_slice(&std::fs::read(arg("--target")?).map_err(|_| "config_io")?)
            .map_err(|_| "invalid_config")?;
    let digest = devdesk_domain::MaterialRef::digest(&bytes);
    let version = cfg["version"].as_u64().ok_or("missing_version")?;
    let listing = args.iter().any(|x| x == "--inventory");
    if !listing {
        offer::report(&cfg, &bytes)?;
    }
    let b = ServiceBundle::open(&bytes, &digest, text(&cfg, "service")?, version)
        .map_err(|e| e.message)?;
    let inventory = if listing {
        b.inventory().map_err(|e| e.message)?
    } else {
        binding::preflight(b.contract(), &cfg)?;
        let found = validate(&cfg, &b, clock())?;
        bridge::definitions(&cfg)?;
        found
    };
    let mut report = json!({"digest":digest,"inventory":inventory,"checked":!args.iter().any(|x|x=="--inventory"),
        "warnings":durability::warnings(&cfg),"configuration":check::target(&cfg)});
    if args.iter().any(|x| x == "--database") {
        // With the account the target names, as the process will use it.
        let said = devdesk_adapters::service_cluster::separation(text(&cfg, "database")?)?;
        if said["separated"] != true {
            journal::write(
                Warn,
                "tenants.not_separated",
                json!({"code":said["reason"]}),
            );
        }
        report["separation"] = said;
    }
    println!("{report}");
    Ok(())
}

/// A stale owner still records what it observed. The record, stage pin and fingerprint survive
/// a subsequent failed step commit, and the next owner of the same step may use them.
pub(super) fn run_external(
    c: &Cluster,
    lease: &lease::Lease,
    r: &Value,
    effect: &Value,
    pending: &mut Option<object_generation::Stage>,
    call: impl FnOnce(&mut Option<object_generation::Stage>) -> Outcome<Value>,
) -> Outcome<Value> {
    let plan = kernel::prepare(r, effect).map_err(|e| e.code)?;
    let key = &plan.command_id;
    let current = |t: &mut Tx| -> Outcome<Value> {
        let live = t.get("request", text(r, "id")?)?;
        kernel::decision::revalidate(r, &live, &plan, effect, t.now, false).map_err(|_| "stale")?;
        Ok(live)
    };
    let previous = c.db.shared(|t| {
        let live = current(t)?;
        checked(live["intent"]["effect"] == *effect, "intent_conflict")?;
        let mut fact = t.get("external_fact", key)?;
        if fact["stale"] == true && kernel::decision::reverify(&fact, &live, &plan, effect).is_ok()
        {
            fact["stale"] = json!(false);
            fact["reverified"] = json!({"epoch":live["epoch"],"node":live["node"],"at":t.now});
            t.put("external_fact", key, &fact, None)?;
        }
        Ok(fact)
    })?;
    if !previous.is_null() {
        kernel::decision::reverify(&previous, r, &plan, effect).map_err(|e| {
            if e.code == "blocked" {
                "intent_conflict".to_owned()
            } else {
                e.code
            }
        })?;
        return Ok(previous["receipt"].clone());
    }
    let value = call(pending)?;
    let basis = kernel::decision::basis(r, &plan, effect);
    let owner = |fact: &Value| {
        ["epoch", "node", "revision"]
            .iter()
            .all(|k| fact[*k] == r[*k])
    };
    let stale = lease.insist(c, |t| {
        let gone = current(t).is_err();
        let old = t.get("external_fact", key)?;
        if !old.is_null() && owner(&old) {
            return Ok(old["stale"] == true);
        }
        let stale = gone || recheck(c, r, t.now).is_err();
        let fact = json!({"request":r["id"],"step":r["step"],"epoch":r["epoch"],"node":r["node"],
            "revision":r["revision"],"effect":hash(effect),"basis":basis,"receipt":value,
            "stale":stale,"at":t.now});
        if let Some(stage) = pending.as_ref() {
            stage.pin(t)?;
        }
        if old.is_null() {
            t.put("external_fact", key, &fact, None)?;
            return Ok(stale);
        }
        t.put("late_external_fact", &hash(&fact), &fact, None)?;
        Ok(true)
    })?;
    checked(!stale, "stale")?;
    Ok(value)
}

/// Supplement (never bypass) the normal operation, actor, approval and target
/// checks. Existing commitments can still be observed and unwound without a
/// package. Positive authority for a new business action is never inferred.
pub(super) fn recovery_command(r: &Value, actor: &Value, body: &Value) -> Outcome<()> {
    let cancelling = r["status"] == "cancelling";
    let allowed = match body["op"].as_str() {
        Some("submit_evidence") => true,
        Some("claim") => cancelling && actor["role"] == "compensator" && !saga::active(r),
        Some("finish") => {
            cancelling
                && actor["role"] == "compensator"
                && matches!(body["status"].as_str(), Some("cancelled" | "failed"))
        }
        Some("command") | None => match body["command"]["kind"].as_str() {
            Some(
                "audit" | "inspect" | "assessment" | "revoke" | "reject" | "cancel" | "correction"
                | "extend_probes" | "probe" | "receive" | "reconcile" | "acknowledge",
            ) => true,
            Some("approve") => cancelling,
            Some("plan") => {
                cancelling
                    && actor["role"] == "compensator"
                    && body["command"]["spec"]["reverse"].is_string()
            }
            Some("permit" | "dispatch") => cancelling && actor["role"] == "compensator",
            _ => false,
        },
        _ => false,
    };
    checked(allowed, "recovery_only")
}
