//! Service identity survives a UI change. Old invocations always use the
//! immutable runtime in their original ZIP, never the successor's code.
use super::*;

pub(super) fn validate(manifest: &Manifest) -> Result<()> {
    let mut business_ids = BTreeSet::new();
    let mut assigned = BTreeSet::new();
    for b in &manifest.businesses {
        require(business_ids.insert(b["id"].as_str()), "业务标识重复")?;
        for key in b["services"].as_array().into_iter().flatten() {
            require(
                assigned.insert((key["id"].as_str(), key["version"].as_u64()))
                    && manifest.services.iter().any(|s| same(s, key)),
                "业务引用了未声明或属于其他业务的服务",
            )?;
        }
        if let Some(entry) = b["entry"].as_str() {
            require(
                manifest.files.contains_key(entry)
                    && manifest.ui.as_ref().is_some_and(|ui| {
                        ui.targets
                            .iter()
                            .flat_map(|t| &t.bindings)
                            .any(|binding| binding.entry == entry)
                    }),
                "业务页面未绑定到清单中的入口",
            )?;
        }
    }
    if let Some(upgrade) = &manifest.upgrade {
        require(
            business_ids.contains(&upgrade["business"].as_str()),
            "升级目标不在业务清单中",
        )?;
    }
    if let Some(source) = &manifest.source {
        require(
            super::extension::valid_source(source, &manifest.id),
            "包来源信息不完整",
        )?;
    }
    Ok(())
}

fn same(s: &Value, key: &Value) -> bool {
    s["id"] == key["id"] && s["version"] == key["version"]
}

impl DomainPackages {
    pub fn service_manifest(&self, bytes: &[u8]) -> Result<Value> {
        let package = Package::read(bytes, Some(&self.root))?;
        let m = &package.manifest;
        require(
            m.runtime.as_ref().is_some_and(|r| {
                r.entry.ends_with(".mjs")
                    && r.project_connection.is_none()
                    && r.handlers
                        .values()
                        .all(|h| h.core.is_none() && h.entities.is_none())
            }) && m.integration_templates.is_none()
                && m.extensions.is_empty()
                && m.requires.extensions.is_empty()
                && !m.businesses.is_empty(),
            "受管服务候选须使用沙箱 JavaScript 运行端，不得包含外部扩展或原生依赖",
        )?;
        Ok(
            json!({"id":m.id,"version":m.version,"title":m.title,"businesses":m.businesses,"services":m.services,
            "source":m.source,"upgrade":m.upgrade,"requires":m.requires,"has_ui":m.ui.is_some() || m.files.keys().any(|name|name.starts_with("ui/")),
            "declared_types":package.entity_types.keys().collect::<Vec<_>>(),
            "service_digests":service_digests(&package)}),
        )
    }
}

impl DomainPackages {
    /// The candidate's service manifest, with the per-service digests of the
    /// baseline archive the criteria name (`unchanged_services.baseline_digest`)
    /// under `baseline_service_digests`, so R10 can be checked against it.
    pub fn service_manifest_against(&self, bytes: &[u8], criteria: &Value) -> Result<Value> {
        let mut manifest = self.service_manifest(bytes)?;
        if let Some(baseline) = criteria["unchanged_services"]["baseline_digest"].as_str() {
            let domain = criteria["package_id"].as_str().unwrap_or_default();
            let old = Package::read(&self.release_source(domain, baseline)?, Some(&self.root))?;
            manifest["baseline_service_digests"] = service_digests(&old);
        }
        Ok(manifest)
    }
}

/// Services that a switch from `old` to `new` leaves exactly as they were: the
/// same contract and the same code (digests and module), and no calls to other
/// services (a caller's internal bindings name its package digest). A request
/// of such a service that started on `old` may finish after the switch.
pub(super) fn steady(old: &Package, new: &Package) -> Vec<String> {
    let (before, after) = (service_digests(old), service_digests(new));
    let calls_out = |key: &str| {
        new.manifest.services.iter().any(|s| {
            format!("{}:{}", s["id"].as_str().unwrap_or_default(), s["version"]) == key
                && s.get("dependencies").is_some()
        })
    };
    before
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, digests)| after.get(key.as_str()) == Some(*digests) && !calls_out(key))
        .map(|(key, _)| key.clone())
        .collect()
}

impl DomainPackages {
    /// The services a switch from the installed `active` package to the
    /// candidate `bytes` leaves unchanged (see `steady`).
    pub fn steady_services(&self, domain: &str, active: &str, bytes: &[u8]) -> Result<Vec<String>> {
        let old = Package::read(&self.release_source(domain, active)?, Some(&self.root))?;
        Ok(steady(&old, &Package::read(bytes, Some(&self.root))?))
    }

    /// The services unchanged between two installed packages of `domain`.
    pub fn steady_between(&self, domain: &str, old: &str, new: &str) -> Result<Vec<String>> {
        if old == new {
            let package = Package::read(&self.release_source(domain, new)?, Some(&self.root))?;
            return Ok(service_digests(&package)
                .as_object()
                .map(|m| m.keys().cloned().collect())
                .unwrap_or_default());
        }
        let before = Package::read(&self.release_source(domain, old)?, Some(&self.root))?;
        let after = Package::read(&self.release_source(domain, new)?, Some(&self.root))?;
        Ok(steady(&before, &after))
    }
}

/// Each service's two digests, keyed `id:version`: the contract (the service's
/// manifest item, exactly as declared) and the code (the module its handler
/// runs from). A service in its own directory (`services/<id>/handler.mjs`)
/// has a code digest of its own; services sharing `runtime.entry` share it,
/// so a change to that file changes every one of them.
pub(super) fn service_digests(package: &Package) -> Value {
    let runtime = package.manifest.runtime.as_ref();
    let mut out = serde_json::Map::new();
    for service in &package.manifest.services {
        let entry = runtime.and_then(|runtime| {
            let handler = runtime.handlers.get(service["handler"].as_str()?)?;
            Some(runtime.entry_of(handler).to_owned())
        });
        let code = entry
            .as_ref()
            .and_then(|path| package.files.get(path))
            .map(|bytes| devdesk_domain::MaterialRef::digest(bytes));
        out.insert(
            format!(
                "{}:{}",
                service["id"].as_str().unwrap_or_default(),
                service["version"]
            ),
            json!({"entry":entry,"contract_sha256":configuration_hash(service),
                "code_sha256":code}),
        );
    }
    Value::Object(out)
}
