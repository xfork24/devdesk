//! The packages of a deployment file against the file: whether it trusts them, and whether it gives
//! them everything their contracts ask for. The rules are those of the start, asked one by one, so
//! that the first refusal does not hide the others.
use super::together::Rules;
use super::*;
use devdesk_core::service_binding;
use kernel::capability;

pub(super) fn rules(who: Who, cfg: &Value, found: &mut Vec<Finding>) {
    let without = cfg["transaction_only"] == true || cfg["recovery_only"] == true;
    let mut rules = Rules { cfg, found };
    if who.role().is_none() || without || !rules.sound(&["service", "version", "packages"]) {
        return;
    }
    for (digest, path) in cfg["packages"].as_object().into_iter().flatten() {
        let at = ["packages", digest.as_str()];
        let data = match std::fs::read(path.as_str().unwrap_or_default()) {
            Ok(data) => data,
            Err(error) => {
                rules.file(&at, "可以读取的领域包", &error.to_string());
                continue;
            }
        };
        let actual = devdesk_domain::MaterialRef::digest(&data);
        if actual != *digest {
            let found = format!("文件的摘要是 {actual}");
            rules.file(&at, "SHA-256 与名称相同的领域包", &found);
            continue;
        }
        let service = cfg["service"].as_str().unwrap_or_default();
        let version = cfg["version"].as_u64().unwrap_or_default();
        match ServiceBundle::open(&data, digest, service, version) {
            Ok(bundle) => rules.package(&at, &bundle),
            Err(error) => {
                rules.file(&at, "含有这个 service 和 version 的领域包", &error.message);
            }
        }
    }
}

impl Rules<'_> {
    fn file(&mut self, at: &[&str], expected: &str, found: &str) {
        self.conflict(at, expected, found);
        if let Some(last) = self.found.last_mut() {
            last.kind = Kind::File;
        }
    }
    fn package(&mut self, at: &[&str], bundle: &ServiceBundle) {
        let before = self.found.len();
        let now = admission::clock();
        let lists = ["trusted_keys", "authorized_digests", "revoked_digests"];
        if self.sound(&lists) && self.sound(&["packages", "withdrawals_file"]) {
            let trusted = admission::live_policy(self.cfg)
                .and_then(|policy| admission::trust(self.cfg, bundle, &policy));
            if let Err(code) = trusted {
                self.conflict(at, "本部署信任的领域包", &code);
            }
        }
        self.transactions(bundle, now);
        if let Ok(manifest) = bundle.inventory()
            && manifest["explicit"] == true
        {
            self.grants(&manifest, now);
            self.positions(bundle, now);
        }
        // Whatever was not asked for itself. A mistake that is known already is not repeated.
        if before == self.found.len()
            && self.sound(&["packages", "withdrawals_file"])
            && let Err(code) = admission::validate(self.cfg, bundle, now)
        {
            self.conflict(at, "本部署能够满足的领域包", &code);
        }
    }
    fn transactions(&mut self, bundle: &ServiceBundle, now: u64) {
        let contract = bundle.contract();
        for (name, _) in contract["transactions"].as_object().into_iter().flatten() {
            let Ok(rule) = service_binding::declaration(contract, name) else {
                continue;
            };
            let targets = &self.cfg["transaction_targets"];
            let Ok(offered) = service_binding::authorize(contract, targets, name) else {
                let expected = "满足包中声明的目标能力：目标、单位、键空间，以及声明要求的各项支持";
                self.conflict(&["transaction_targets", name], expected, "没有写，或不满足");
                continue;
            };
            let at = ["saga_targets", rule.target.as_str()];
            if rule.saga.is_none() || !self.sound(&["saga_targets"]) {
                continue;
            }
            if self.cfg["saga_targets"].get(&rule.target).is_none() {
                self.conflict(&at, "包中 Saga 操作使用的目标", "没有写");
            } else if let Err(code) = saga::policy(self.cfg, &rule, &offered, now) {
                self.conflict(&at, "证书证明了包中声明所需的能力", &code);
            }
        }
    }
    /// Every capability that is not granted. The rule names one at a time.
    fn grants(&mut self, manifest: &Value, now: u64) {
        let mut snapshot = self.cfg["capability_snapshot"].clone();
        let at = ["capability_snapshot"];
        if !snapshot.is_object() {
            self.conflict(
                &at,
                "包声明了 execution_v1，须写出本部署提供的能力",
                "没有写",
            );
            return;
        }
        let mut missing = vec![];
        while let Err(error) = capability::authorize(manifest, &snapshot, now) {
            let why: Value = serde_json::from_str(&error.message).unwrap_or_default();
            let name = why["operation"].clone();
            if why["reason"] != "missing_or_revoked_grant" || missing.contains(&name) {
                break;
            }
            let denied = snapshot["deny"].as_array().cloned().unwrap_or_default();
            snapshot["deny"] = denied.into_iter().filter(|one| *one != name).collect();
            let mut grants = snapshot["grants"].as_array().cloned().unwrap_or_default();
            grants.push(name.clone());
            snapshot["grants"] = json!(grants);
            missing.push(name);
        }
        if !missing.is_empty() {
            let names: Vec<_> = missing.iter().filter_map(Value::as_str).collect();
            let found = format!("缺少 {}", names.join("、"));
            self.conflict(
                &["capability_snapshot", "grants"],
                "包需要的全部能力",
                &found,
            );
        }
        for row in manifest["services"].as_object().into_iter().flatten() {
            let (service, version) = (&row.1["service"], &row.1["version"]);
            let name = service.as_str().unwrap_or_default();
            if *service != manifest["service"]
                && self.cfg["internal_services"][name]["version"] != *version
            {
                let expected = format!("授权包内的私有服务，version 为 {version}");
                self.conflict(&["internal_services", name], &expected, "没有授权");
            }
        }
    }
    fn positions(&mut self, bundle: &ServiceBundle, now: u64) {
        let contract = bundle.contract();
        let declared = capability::declaration(contract);
        for role in declared["roles"].as_array().into_iter().flatten() {
            let role = role.as_str().unwrap_or_default();
            if let Err(code) = agent_provider::preflight(self.cfg, contract, role, now) {
                let expected = "包允许的模型中，至少一个候选可用并在费用上限内";
                self.conflict(&["agent_providers", role], expected, &code);
            }
            let binding = &self.cfg["agents"][role];
            if capability::agent(contract, role, binding).is_err() {
                let expected = "包中声明的执行主体、模型和工具，工具一项不缺也不多";
                self.conflict(&["agents", role], expected, "没有写，或不符");
            }
        }
    }
}

/// What the start itself would refuse, if nothing else was found.
pub(super) fn start(who: Who, cfg: &Value, found: &[Finding]) -> Option<Finding> {
    let role = who.role()?;
    if found.iter().any(|finding| !finding.works) {
        return None;
    }
    let code = deployment::Plan::new(role, cfg, 1).err()?;
    let expected = match code.as_str() {
        "delegation_denied" => {
            "被委托的配置与 dependencies 一致，在 delegators 中授权本作用域，\
             与本部署同一租户、不同环境，且没有 tokens、webhook、managed_release"
        }
        "wrong_database" => "transport 为 local 时，两份配置的 database 和 durability 相同",
        _ => "可以启动的配置",
    };
    let at = match code.as_str() {
        "delegation_denied" | "wrong_database" => vec!["dependencies".to_owned()],
        _ => vec![],
    };
    Some(Finding::new(at, Kind::Conflict, expected, code))
}
