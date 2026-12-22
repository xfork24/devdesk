//! Build a managed SDK archive only from immutable, authorized delivery receipts.
//! The receiving project gets a fresh material, never a path into the source tree.
use super::*;
use devdesk_core::{Engine, workflow_delegation as ledger};
use devdesk_domain::{Result, configuration_hash, require};

mod acceptance;
pub(super) mod contract;
pub(super) mod plan;
mod protocol;
pub(super) use protocol::PROTOCOLS;
pub(super) mod receipt;
pub(super) mod repair;
pub(super) mod reuse;
pub(super) const ENTRY: &str = "sdk.domain-package.v1";
pub(super) const SERVICE_ENTRY: &str = "sdk.domain-package.v2";
pub(super) fn managed(name: &Value) -> bool {
    matches!(name.as_str(), Some(ENTRY | SERVICE_ENTRY))
}

pub(super) fn validate(source: &Engine, ticket: &Value, entry: &Value) -> Result<()> {
    if !managed(&entry["name"]) {
        return Ok(());
    }
    let req = &ticket["request"];
    let data = &req["data"];
    provider(&entry["name"])?;
    if entry["name"] == SERVICE_ENTRY {
        contract::validate(ticket, entry)?;
        let root = ticket["root"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "缺少委托根"))?;
        let execution = ticket["execution"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "缺少发起执行"))?;
        ensure_current(source, root, execution, ticket)?;
    }
    require(
        entry["origin_field"] == "origin"
            && entry["result_ports"] == json!(["result"])
            && data["request_revision"] == req["revision"]
            && req["revision"].as_u64().is_some_and(|r| r > 0),
        "受管构建须保留请求修订、委托来源和唯一结果端口",
    )?;
    path(data)?;
    if let Some(repair) = data.get("repair_of") {
        let id = repair["delegation_id"]
            .as_str()
            .filter(|s| is_digest(s))
            .ok_or_else(|| err("invalid_params", "缺少原委托编号"))?;
        let old = ledger::item(source, &format!("out:{id}"))?.value;
        validate_repair(ticket, &old, |id| {
            Ok(ledger::item(source, &format!("out:{id}"))?.value)
        })?;
        if entry["name"] == SERVICE_ENTRY {
            check_repair_basis(ticket, &old)?;
        }
    }
    Ok(())
}

/// A repair continues the delivered candidate under the same signature,
/// authorization and contract. Its acceptance criteria are its own: a returned
/// retest or a newly found scenario is stated there.
fn check_repair_basis(ticket: &Value, old: &Value) -> Result<()> {
    require(
        super::release::same_basis(&old["source_basis"], &ticket["source_basis"])
            && old["report"]["package"]["commit"].is_string(),
        "修复必须沿用已交付候选、原授权和原 H1",
    )
}

fn ensure_current(engine: &Engine, root: &str, execution: &str, ticket: &Value) -> Result<()> {
    super::release::validate_ticket_source(engine, root, execution, ticket)
}

pub(super) fn provider(name: &Value) -> Result<Arc<dyn devdesk_core::PlatformExtension>> {
    let mut providers = devdesk_core::registered_platform_extensions()
        .into_iter()
        .filter(|ext| ext.provides_package_source(name.as_str().unwrap_or_default()));
    let selected = providers
        .next()
        .ok_or_else(|| err("extension_unavailable", "此 Host 未配置受管源码导出"))?;
    require(providers.next().is_none(), "受管源码导出提供方不唯一")?;
    Ok(selected)
}

pub(super) fn preflight(entry: &Value, config: &Value) -> Result<()> {
    if managed(&entry["name"]) {
        provider(&entry["name"])?.check_package_source(config)?;
    }
    Ok(())
}

pub(super) fn require_new_revision(
    engine: &Engine,
    root: &str,
    request: &Value,
    basis: &Value,
) -> Result<()> {
    let Some(active) = ledger::get(engine, &format!("root:{root}"))? else {
        return Ok(());
    };
    for id in active.value["pending"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let prior = ledger::item(engine, &format!("out:{id}"))?.value;
        if prior["change_request"].is_object() && managed(&prior["request"]["entry"]) {
            check_replacement(&prior, request, basis)?;
        }
    }
    Ok(())
}

fn check_replacement(prior: &Value, request: &Value, basis: &Value) -> Result<()> {
    let old = &prior["source_basis"];
    require(
        prior["status"] == "cancelled"
            && old["confirmation_id"].is_string()
            && old["output_id"].is_string()
            && basis["confirmation_id"].is_string()
            && basis["output_id"].is_string()
            && basis["confirmation_id"] != old["confirmation_id"]
            && basis["output_id"] != old["output_id"]
            && old["digest"].is_string()
            && basis["digest"].is_string()
            && basis["digest"] != old["digest"]
            && prior["request"]["request_key"] == request["request_key"]
            && prior["request"]["destination"] == request["destination"]
            && request["revision"]
                .as_u64()
                .zip(prior["request"]["revision"].as_u64())
                .is_some_and(|(new, old)| new > old),
        "业务变更须等原受托工作停止、分析师重新交付并由人重签需求，再沿用原请求键递增修订",
    )
}

pub(super) fn require_current(engine: &Engine, root: &str, route: &Value) -> Result<()> {
    let current = ledger::get(engine, &format!("root:{root}"))?;
    let empty = json!({});
    let latest = current
        .as_ref()
        .map(|r| &r.value["latest_by_key"])
        .unwrap_or(&empty);
    validate_current(latest, route)?;
    if route["route"] == "delegated" {
        let id = route["delegation_id"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "缺少制品委托编号"))?;
        let ticket = ledger::item(engine, &format!("out:{id}"))?.value;
        let execution = ticket["execution"]
            .as_str()
            .ok_or_else(|| err("invalid_params", "委托缺少原执行"))?;
        let basis = super::release::signed_requirements_input(engine, root, execution)?;
        require(
            ticket["change_request"].is_null()
                && ticket
                    .get("source_basis")
                    .is_none_or(|stored| super::release::same_basis(stored, &basis))
                && ticket["root"] == root
                && ticket["report_digest"] == configuration_hash(&ticket["report"])
                && ticket["request"]["revision"] == ticket["report"]["package"]["request_revision"],
            "委托原件、回报和制品版本不符",
        )?;
    }
    Ok(())
}

fn validate_current(latest: &Value, route: &Value) -> Result<()> {
    let mut active = latest
        .as_object()
        .into_iter()
        .flat_map(|entries| entries.values())
        .filter(|entry| managed(&entry["entry"]));
    require(
        match route["route"].as_str() {
            Some("direct") => route["delegation_id"] == "" && active.next().is_none(),
            Some("delegated") => active.any(|entry| entry["id"] == route["delegation_id"]),
            _ => false,
        },
        "实现路径必须采用本工作当前有效的委托版本",
    )
}

fn validate_repair(
    ticket: &Value,
    old: &Value,
    mut prior: impl FnMut(&str) -> Result<Value>,
) -> Result<()> {
    let req = &ticket["request"];
    let repair = &req["data"]["repair_of"];
    let from = old["request"]["revision"].as_u64().unwrap_or(0);
    let to = req["revision"].as_u64().unwrap_or(0);
    require(
        matches!(old["status"].as_str(), Some("reported" | "accepted"))
            && old["id"] == repair["delegation_id"]
            && old["source"] == ticket["source"]
            && old["root"] == ticket["root"]
            && old["request"]["destination"] == req["destination"]
            && old["request"]["entry"] == req["entry"]
            && old["request"]["request_key"] == req["request_key"]
            && from > 0
            && to > from
            && to - from <= 64
            && old["report_digest"] == repair["report_digest"]
            && old["report_digest"] == configuration_hash(&old["report"])
            && repair["defect"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty()),
        "修复须引用本流程同一委托的已交付回报、摘要与待修复问题",
    )?;
    // A cancelled planning attempt has no package. Never skip a live,
    // uncertain or delivered revision, even if its predecessor was signed.
    for revision in from + 1..to {
        let id = ledger::ticket_id(
            ticket["source"].as_str().unwrap_or_default(),
            ticket["root"].as_str().unwrap_or_default(),
            req["request_key"].as_str().unwrap_or_default(),
            revision,
        );
        let skipped = prior(&id)?;
        let previous = &skipped["request"];
        require(
            req["entry"] == SERVICE_ENTRY
                && old["status"] == "accepted"
                && skipped["id"] == id
                && skipped["root"] == ticket["root"]
                && skipped["source"] == ticket["source"]
                && super::release::same_basis(&skipped["source_basis"], &old["source_basis"])
                && super::release::same_basis(&skipped["source_basis"], &ticket["source_basis"])
                && previous["entry"] == req["entry"]
                && previous["destination"] == req["destination"]
                && previous["request_key"] == req["request_key"]
                && previous["revision"] == revision
                && previous["data"]["service"] == req["data"]["service"]
                && previous["data"]["repair_of"]["delegation_id"] == old["id"]
                && previous["data"]["repair_of"]["report_digest"] == old["report_digest"]
                && skipped["service_baseline"] == old["report"]["package"]["commit"]
                && skipped["status"] == "cancelled"
                && skipped["service_stop"] == true
                && matches!(
                    skipped["delivery"].as_str(),
                    Some("planning_cancelled" | "not_started")
                )
                && skipped["report"].is_null()
                && skipped["report_digest"].is_null(),
            "中间修复票必须与原交付同源、授权相同且核实未进入开发就已停止，否则不得另发",
        )?;
    }
    Ok(())
}

fn path(data: &Value) -> Result<&str> {
    let ctx = &data["implementation_context"];
    let Some(spec) = ctx.get("package_path") else {
        return Ok(".");
    };
    let path = spec.as_str().unwrap_or_default();
    require(
        path == "."
            || (path.len() <= 1024
                && !path.contains(['\\', ':', '*'])
                && !path.chars().any(char::is_control)
                && path
                    .split('/')
                    .all(|p| !matches!(p, "" | "." | "..") && !p.eq_ignore_ascii_case(".git"))),
        "领域包源码位置必须是仓库内相对目录",
    )?;
    Ok(path)
}

pub(super) use build::{archive, attach, check_candidate};
mod build {
    use super::*;
    use crate::material_processor::{execute, python, sdk_root};
    use devdesk_domain::MaterialRef;
    use std::{fs, path::Path, process::Command};

    pub(in crate::domains::handoff) fn storage(e: impl std::fmt::Display) -> Error {
        err("storage", e.to_string())
    }
    pub(in crate::domains::handoff) fn value<'a>(obj: &'a Value, key: &str) -> Result<&'a str> {
        obj[key]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| err("invalid_params", format!("交付缺少 {key}")))
    }

    // The SDK performs schema validation with its own Python interpreter. It never
    // invokes a package build script. Limit Node's reads to the SDK and exported tree.
    pub(in crate::domains) fn archive(
        source: &Path,
        out: &Path,
        signing_key: Option<&std::ffi::OsStr>,
    ) -> Result<Vec<u8>> {
        let sdk = sdk_root()?;
        let scratch = tempfile::tempdir_in(
            out.parent()
                .ok_or_else(|| err("invalid_params", "缺少构建临时目录"))?,
        )
        .map_err(storage)?;
        let mut cmd = Command::new("node");
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("DEVDESK_PYTHON", python(&sdk))
            .env("TMPDIR", scratch.path())
            .env("TEMPDIR", scratch.path())
            .current_dir(&sdk)
            .args(["--permission", "--allow-child-process"])
            .arg(format!("--allow-fs-write={}", scratch.path().display()))
            .arg(format!("--allow-fs-read={}", scratch.path().display()))
            .arg(format!("--allow-fs-read={}", sdk.display()))
            .arg(format!("--allow-fs-read={}", source.display()))
            .arg(format!("--allow-fs-write={}", out.display()));
        for item in [
            "schemas",
            "kernel",
            "worker/bootstrap.mjs",
            "crates/adapters/runtime/domain-worker.mjs",
        ] {
            for available in sdk.ancestors().take(3).map(|dir| dir.join(item)) {
                // SDK discovery probes the nearest location first.
                cmd.arg(format!("--allow-fs-read={}", available.display()));
                if available.exists() {
                    break;
                }
            }
        }
        cmd.arg(sdk.join("cli/devdesk-domain.mjs"))
            .arg("build")
            .arg(source)
            .arg("--out")
            .arg(out);
        execute(cmd, vec![], 128 * 1024)?;
        if let Some(key) = signing_key {
            // Signing is a separate process. The source resolver cannot read the key.
            let manifest: Value =
                serde_json::from_slice(&fs::read(source.join("domain.json")).map_err(storage)?)
                    .map_err(storage)?;
            let domain = value(&manifest, "id")?;
            let mut sign = Command::new("node");
            sign.env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .current_dir(&sdk)
                .arg(sdk.join("cli/devdesk-domain.mjs"))
                .arg("sign")
                .arg(out)
                .arg("--key")
                .arg(fs::canonicalize(key).map_err(storage)?)
                .arg("--publisher")
                .arg(domain)
                .arg("--key-id")
                .arg(format!("{domain}-key"));
            execute(sign, vec![], 32768)?;
        }
        fs::read(out).map_err(storage)
    }

    // Preview and final packaging execute the same SDK against separately
    // exported immutable trees. Only the synchronized result may be signed.
    /// Runs the SDK trial runner on a candidate and returns its raw reply.
    fn run_trial(request: &Value) -> Result<Value> {
        let sdk = sdk_root()?;
        let root = request["archive"]
            .as_str()
            .and_then(|a| Path::new(a).parent())
            .ok_or_else(|| err("storage", "缺少试装目录"))?;
        let mut cmd = Command::new(python(&sdk));
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("LANG", "en_US.UTF-8")
            .env("HOME", root)
            .env("DEVDESK_SDK", &sdk)
            .env("DEVDESK_PYTHON", python(&sdk))
            .args(["-E", "-B"])
            .arg(sdk.join("lib/materials/domain_trial.py"))
            .envs(devdesk_adapters::local_ocr::trial_env())
            .envs(crate::domains::trial_toolchain::browser_env())
            .current_dir(root);
        if let Some(endpoint) = crate::material_processor::docker_endpoint() {
            cmd.env("DOCKER_HOST", endpoint);
        }
        let reply = crate::material_processor::execute_with_timeout(
            cmd,
            serde_json::to_vec(request).map_err(storage)?,
            4 * 1024 * 1024,
            std::time::Duration::from_secs(300),
        )?;
        serde_json::from_slice(&reply).map_err(storage)
    }

    fn build_tree(
        w: &Workspace,
        target: &Engine,
        ticket: &Value,
        tree: &Path,
        scratch: &Path,
        proof: &mut Value,
        final_build: bool,
    ) -> Result<Vec<u8>> {
        let project = value(&ticket["request"], "destination")?;
        let directory = path(&ticket["request"]["data"])?;
        let signing = if final_build {
            std::env::var_os("DEVDESK_DOMAIN_SIGN_KEY")
        } else {
            None
        };
        let sdk = sdk_root()?;
        let release: Value =
            serde_json::from_slice(&fs::read(sdk.join("package.json")).map_err(storage)?)
                .map_err(storage)?;
        proof["build"] = json!({"command":["devdesk-domain","build",directory,"--out","package.zip"],
                "sdk_version":release["version"], "catalog_sha256":MaterialRef::digest(&fs::read(sdk.join("catalog.json")).map_err(storage)?)});
        if ticket["request"]["entry"] == SERVICE_ENTRY {
            // Stamp only the private export, after proving the actual merge.
            // A commit cannot include its own future hash.
            let path = tree.join(directory).join("domain.json");
            devdesk_adapters::reject_symlink(&path)?;
            let raw = fs::read(&path).map_err(storage)?;
            let mut declared: Value = serde_json::from_slice(&raw).map_err(storage)?;
            let connection = target
                .store
                .project_metadata()?
                .connection
                .unwrap_or_default();
            let metadata = json!({"engineering":project,"repository":value(&connection,"repository")?,
                    "commit":proof["commit"],"package_path":directory,
                    "confirmation":ticket["source_basis"]["confirmation_id"],
                    "blueprint":ticket["source_basis"]["public_blueprint"]});
            require(
                declared.is_object() && declared["id"] == metadata["blueprint"]["domain"],
                "工程目录或签署领域不匹配",
            )?;
            declared["source"] = metadata.clone();
            let stamped = serde_json::to_vec_pretty(&declared).map_err(storage)?;
            fs::write(&path, &stamped).map_err(storage)?;
            proof["build"]["source"] = metadata;
            proof["build"]["original_sha256"] = json!(MaterialRef::digest(&raw));
            proof["build"]["stamped_sha256"] = json!(MaterialRef::digest(&stamped));
        }
        let bytes = archive(
            &tree.join(directory),
            &scratch.join("package.zip"),
            signing.as_deref(),
        )?;
        if let Some(change) = ticket["source_basis"].get("extension") {
            w.domain_packages()?
                .check_business_successor(change, &bytes)?;
        }

        if ticket["request"]["entry"] == SERVICE_ENTRY {
            let manifest = w
                .domain_packages()?
                .service_manifest_against(&bytes, acceptance::criteria(ticket)?)?;
            contract::candidate(ticket, &manifest, proof)?;
        }

        Ok(bytes)
    }

    pub(in crate::domains) fn check_candidate(
        w: &Workspace,
        engine: &Engine,
        owner: &str,
        revision: &str,
    ) -> Result<Option<Value>> {
        let Some(parent) = ledger::get(engine, &format!("parent:{owner}"))? else {
            return Ok(None);
        };
        let id = value(&parent.value, "id")?;
        let incoming = ledger::item(engine, &format!("in:{id}"))?;
        let ticket = &incoming.value;
        if ticket["request"]["entry"] != SERVICE_ENTRY {
            return Ok(None);
        }
        let project = value(&ticket["request"], "destination")?;
        require(
            ticket["target_owner"] == owner
                && engine.store.project_id().as_deref() == Some(project)
                && ticket["id"] == id
                && ticket["status"] == "running"
                && ticket["service_stop"] != true,
            "受托任务已停止或候选与原票不符",
        )?;
        let root = std::path::PathBuf::from(w.global.root());
        let directory = path(&ticket["request"]["data"])?;
        let scratch = crate::materials::scratch(engine)?;
        let tree = scratch.path().join("source");
        let export = provider(&ticket["request"]["entry"])?
            .export_candidate(&root, project, revision, directory, &tree)?;
        // A report binds to exact source content, not a branch or commit
        // label. Re-export to verify the tree even when reusing a report.
        let tree_digest = &export["report"]["manifest_digest"];
        let criteria = super::acceptance::criteria(ticket)?;
        let toolchain = super::super::trial_toolchain::current()?;
        let basis = report_basis(ticket, tree_digest, criteria, &toolchain);
        let key = format!("candidate-report:{id}:{}", configuration_hash(&basis));
        let mut report = if let Some(old) = ledger::get(engine, &key)? {
            require(
                old.value["basis"] == basis && old.value["passed"] == true,
                "原候选核验凭据不匹配",
            )?;
            let mut reused = old.value;
            reused["reused"] = json!(true);
            reused
        } else {
            let mut proof = json!({"commit":revision,"source_manifest_digest":tree_digest});
            build_tree(w, engine, ticket, &tree, scratch.path(), &mut proof, false).map_err(
                |e| e.with_context("candidate", json!({"revision":revision,"check":"sdk"})),
            )?;
            // The same acceptance tests the delegating side runs on its build.
            let host = std::env::current_exe().map_err(storage)?;
            if let Some(request) = super::acceptance::tests_request(
                ticket,
                &scratch.path().join("package.zip"),
                &host,
            )? {
                let reply = run_trial(&request)?;
                proof["acceptance_tests"] =
                    super::acceptance::tests_verdict(&reply).map_err(|e| {
                        e.with_context(
                            "candidate",
                            json!({"revision":revision,"check":"acceptance_tests"}),
                        )
                    })?;
                // The Host ran these cases itself: keep its receipt, so the
                // delegating side can adopt it instead of running them again.
                require(
                    toolchain == super::super::trial_toolchain::current()?,
                    "试装期间工具链发生变化，不能签发回执",
                )?;
                super::receipt::keep(
                    engine,
                    ticket,
                    &proof["source_manifest_digest"],
                    &reply["result"],
                    &scratch.path().join("products"),
                    &toolchain,
                )?;
            }
            require(
                toolchain == super::super::trial_toolchain::current()?,
                "候选核验期间工具链发生变化，请重新核对",
            )?;
            let report = json!({"report_id":key,"basis":basis,"passed":true,"checked_revision":revision,
                "checks":{"sdk":true, "contract":true, "public_tests":proof["acceptance_tests"]},
                "reused":false});
            let proof_key = format!("candidate:{id}:{}", configuration_hash(&proof));
            if ledger::get(engine, &proof_key)?.is_none() {
                engine
                    .store
                    .extension_state_put(ledger::NAMESPACE, &proof_key, Some(0), &proof)?;
            }
            engine
                .store
                .extension_state_put(ledger::NAMESPACE, &key, Some(0), &report)?;
            report
        };
        let current = ledger::item(engine, &format!("in:{id}"))?;
        require(
            incoming.revision == current.revision,
            "候选核验期间委托状态变化，请重新核对",
        )?;
        report["revision"] = json!(revision);
        Ok(Some(report))
    }

    fn report_basis(ticket: &Value, tree: &Value, criteria: &Value, toolchain: &Value) -> Value {
        json!({"version":1,"ticket":ticket["id"],"owner":ticket["target_owner"],"source_manifest_digest":tree,
            "criteria_sha256":configuration_hash(criteria),"definition_digest":ticket["source_basis"]["digest"],
            "confirmation_id":ticket["source_basis"]["confirmation_id"],"toolchain":toolchain})
    }

    #[test]
    fn report_identity_follows_content_authority_and_rules() {
        let ticket = json!({"id":"t","target_owner":"w","source_basis":{"confirmation_id":"s","digest":"d"}});
        let basis = |t: &Value, tree: &str, rule: &str, host: &str| {
            report_basis(
                t,
                &json!(tree),
                &json!({"rule":rule}),
                &json!({"host_sha256":host}),
            )
        };
        let original = basis(&ticket, "tree", "v1", "h");
        let mut newer = ticket.clone();
        newer["revision"] = json!(91);
        assert_eq!(original, basis(&newer, "tree", "v1", "h"));
        assert_ne!(original, basis(&ticket, "changed", "v1", "h"));
        assert_ne!(original, basis(&ticket, "tree", "v2", "h"));
        assert_ne!(original, basis(&ticket, "tree", "v1", "other"));
        newer["source_basis"]["confirmation_id"] = json!("replacement");
        assert_ne!(original, basis(&newer, "tree", "v1", "h"));
    }

    pub(in crate::domains) fn attach(
        w: &Workspace,
        source: &Engine,
        target: &Engine,
        ticket: &Value,
        report: &mut Value,
    ) -> Result<()> {
        let id = value(ticket, "id")?;
        let key = format!("package:{id}");
        let fingerprint = configuration_hash(&(report.clone(), &ticket["digest"]));
        let saved = if let Some(saved) = ledger::get(target, &key)? {
            saved.value
        } else {
            let root = std::path::PathBuf::from(w.global.root());
            let project = value(&ticket["request"], "destination")?;
            super::super::release::extension::recheck(w, ticket)?;
            let directory = if let Some(change) = ticket["source_basis"].get("extension") {
                value(change, "package_path")?
            } else {
                path(&ticket["request"]["data"])?
            };
            let scratch = crate::materials::scratch(target)?;
            let tree = scratch.path().join("source");
            let mut proof = provider(&ticket["request"]["entry"])?
                .export_package_source(&root, target, ticket, report, directory, &tree)?;
            let bytes = build_tree(w, target, ticket, &tree, scratch.path(), &mut proof, true)?;
            let review = w.domain_packages()?.review(&bytes)?;
            let seal = target.seal_material(
                project,
                &format!("package-{id}.zip"),
                "domain-package",
                &bytes,
            )?;
            proof["archive_sha256"] = json!(seal.sha256);
            proof["review_digest"] = json!(value(&review, "review_digest")?);
            proof["signature"] = review["signature"].clone();
            proof["acceptance_receipt"] = super::receipt::find(target, ticket, &proof)?;
            let saved = json!({"fingerprint":fingerprint,"proof":proof,"seal":seal});
            target
                .store
                .extension_state_put(ledger::NAMESPACE, &key, Some(0), &saved)?
                .value
        };
        require(
            saved["fingerprint"] == fingerprint,
            "既有构建与本次交付不一致",
        )?;
        let seal: MaterialRef = serde_json::from_value(saved["seal"].clone()).map_err(storage)?;
        let grant = target.share_archive(source, &seal, &format!("package:{id}"))?;
        require(
            grant.sha256 == seal.sha256
                && target.material_delivery(&seal)? == source.material_delivery(&grant)?,
            "委托制品回传与原交付不符",
        )?;
        report["package"] = saved["proof"].clone();
        report["package"]["archive"] = json!(grant);
        super::receipt::share(target, source, id, &mut report["package"])?;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn sdk_build_uses_an_exact_directory_and_rejects_an_external_asset() {
            let tmp = tempfile::tempdir().unwrap();
            let source = tmp.path().join("source");
            let sdk = sdk_root().unwrap();
            let mut init = Command::new("node");
            init.arg(sdk.join("cli/devdesk-domain.mjs"))
                .args(["init", "handoff-example"])
                .arg(&source);
            execute(init, vec![], 32768).unwrap();
            let archive1 = archive(&source, &tmp.path().join("first.zip"), None).unwrap();
            assert!(archive1.starts_with(b"PK"));
            assert_eq!(
                archive(&source, &tmp.path().join("retry.zip"), None).unwrap(),
                archive1
            );
            let public = tmp.path().join("public");
            let private = tmp.path().join("private");
            let mut keys = Command::new("node");
            keys.arg(sdk.join("cli/devdesk-domain.mjs"))
                .args(["keygen", "--out-private"])
                .arg(&private)
                .arg("--out-public")
                .arg(&public);
            execute(keys, vec![], 32768).unwrap();
            let signed = tmp.path().join("signed.zip");
            archive(&source, &signed, Some(private.as_os_str())).unwrap();
            let mut check = Command::new("node");
            check
                .arg(sdk.join("cli/devdesk-domain.mjs"))
                .arg("verify")
                .arg(signed)
                .arg("--public-key")
                .arg(fs::read_to_string(public).unwrap().trim());
            let status = String::from_utf8(execute(check, vec![], 32768).unwrap()).unwrap();
            assert!(status.contains("key_id=handoff-example-key publisher=handoff-example"));
            let file = source.join("domain.json");
            let mut spec: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            fs::write(tmp.path().join("secret.json"), b"{}").unwrap();
            spec["entity_types"] = json!({"$file":"../secret.json"});
            fs::write(&file, serde_json::to_vec(&spec).unwrap()).unwrap();
            assert!(archive(&source, &tmp.path().join("bad.zip"), None).is_err());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_changed_request_requires_a_stopped_receiver_and_fresh_signature_and_delivery() {
        let prior = json!({"status":"cancelled","source_basis":{"confirmation_id":"signed","output_id":"original","digest":"old"},
            "request":{"request_key":"build","revision":1,"destination":"project"}});
        let request = json!({"request_key":"build","revision":2,"destination":"project"});
        let basis = json!({"confirmation_id":"resigned","output_id":"updated","digest":"new"});
        check_replacement(&prior, &request, &basis).unwrap();
        for (key, v) in [
            ("revision", json!(1)),
            ("destination", json!("unrelated")),
            ("request_key", json!("other")),
        ] {
            let mut invalid = request.clone();
            invalid[key] = v;
            assert!(check_replacement(&prior, &invalid, &basis).is_err());
        }
        for key in ["confirmation_id", "output_id", "digest"] {
            let mut stale = basis.clone();
            stale[key] = prior["source_basis"][key].clone();
            assert!(check_replacement(&prior, &request, &stale).is_err());
        }
        let mut pending = prior.clone();
        pending["status"] = json!("cancelling");
        assert!(check_replacement(&pending, &request, &basis).is_err());
    }

    #[test]
    fn an_older_package_cannot_be_used_after_a_new_revision() {
        let latest = json!({"report":{"id":"new","revision":2,"entry":ENTRY}});
        assert!(
            validate_current(&latest, &json!({"route":"delegated","delegation_id":"old"})).is_err()
        );
        assert!(validate_current(&latest, &json!({"route":"direct","delegation_id":""})).is_err());
        validate_current(&latest, &json!({"route":"delegated","delegation_id":"new"})).unwrap();
    }
    #[test]
    fn only_a_proven_stopped_planning_repair_can_be_skipped() {
        let mut old = json!({"id":"original","source":"a","root":"r","source_basis":{"confirmation_id":"h1"},
          "status":"accepted","report":{"package":{"commit":"main"}},
          "request":{"entry":SERVICE_ENTRY,"destination":"b","request_key":"k","revision":2}});
        old["report_digest"] = json!(configuration_hash(&old["report"]));
        let mut next = old.clone();
        next["request"]["revision"] = json!(4);
        next["request"]["data"] = json!({"service":"software-development.package-repair","repair_of":{
            "delegation_id":"original","report_digest":old["report_digest"],"defect":"missing code"}});
        let mut skipped = json!({"source":"a","root":"r","request":next["request"],"source_basis":old["source_basis"],
            "id":ledger::ticket_id("a","r","k",3),"status":"cancelled","delivery":"planning_cancelled",
            "service_baseline":"main","service_stop":true});
        skipped["request"]["revision"] = json!(3);
        validate_repair(&next, &old, |id| {
            assert_eq!(id, skipped["id"]);
            Ok(skipped.clone())
        })
        .unwrap();
        for field in [
            "status",
            "service_stop",
            "source_basis",
            "delivery",
            "report",
            "service_baseline",
            "id",
        ] {
            let mut invalid = skipped.clone();
            invalid[field] = json!("different");
            assert!(
                validate_repair(&next, &old, |_| Ok(invalid.clone())).is_err(),
                "{field}"
            );
        }
        next["request"]["revision"] = json!(5);
        assert!(validate_repair(&next, &old, |_| Ok(skipped.clone())).is_err());
    }
    #[test]
    fn a_repair_may_add_acceptance_cases_but_not_change_what_was_signed() {
        let mut old = json!({"id":"original","source":"a","root":"r","status":"accepted",
            "source_basis":{"confirmation_id":"h1","output_id":"o","digest":"d","authorization":{"step":"implement"},
                "contract":{"goal":"g"},"acceptance_criteria":{"verification":{"cases":[{"kind":"positive"}]}}},
            "report":{"package":{"commit":"main"}},
            "request":{"entry":SERVICE_ENTRY,"destination":"b","request_key":"k","revision":1}});
        old["report_digest"] = json!(configuration_hash(&old["report"]));
        let mut repair = old.clone();
        repair["request"]["revision"] = json!(3);
        repair["request"]["data"] = json!({"service":"repair","repair_of":{
            "delegation_id":"original","report_digest":old["report_digest"],"defect":"empty input"}});
        repair["source_basis"]["acceptance_criteria"]["verification"]["cases"] =
            json!([{"kind":"positive"},{"kind":"negative","reason":"nothing to process"}]);
        // The cancelled planning attempt between them was asked with one more case, too.
        let mut skipped = json!({"source":"a","root":"r","request":repair["request"],
            "source_basis":old["source_basis"],"id":ledger::ticket_id("a","r","k",2),
            "status":"cancelled","delivery":"planning_cancelled","service_baseline":"main","service_stop":true});
        skipped["request"]["revision"] = json!(2);
        validate_repair(&repair, &old, |_| Ok(skipped.clone())).unwrap();
        check_repair_basis(&repair, &old).unwrap();
        for key in [
            "confirmation_id",
            "output_id",
            "digest",
            "authorization",
            "contract",
        ] {
            let mut other = repair.clone();
            other["source_basis"][key] = json!("replaced");
            assert!(check_repair_basis(&other, &old).is_err(), "{key}");
            assert!(
                validate_repair(&other, &old, |_| Ok(skipped.clone())).is_err(),
                "{key}"
            );
        }
        old["report"]["package"] = json!({});
        assert!(check_repair_basis(&repair, &old).is_err());
    }
    #[test]
    fn repair_pins_previous_response_and_revision() {
        let mut old = json!({"id":"first","source":"a","root":"root","status":"reported","report":{"revision":1},
            "request":{"entry":ENTRY,"destination":"b","request_key":"task","revision":1}});
        old["report_digest"] = json!(configuration_hash(&old["report"]));
        let mut new = old.clone();
        new["request"]["revision"] = json!(2);
        new["request"]["data"] = json!({"repair_of":{"delegation_id":"first","report_digest":old["report_digest"],"defect":"wrong total"}});
        validate_repair(&new, &old, |_| unreachable!()).unwrap();
        old["report"]["revision"] = json!(2);
        assert!(validate_repair(&new, &old, |_| unreachable!()).is_err());
        for bad in [
            "../other",
            "private/../outside",
            "/etc",
            ".git/config",
            "pkg/*",
        ] {
            assert!(path(&json!({"implementation_context":{"package_path":bad}})).is_err());
        }
    }
}
