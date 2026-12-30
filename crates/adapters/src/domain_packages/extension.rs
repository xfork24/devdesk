//! Public, package-authored inventory for an extension interview. Never read a
//! tenant project, an execution, agent prompts, credentials, or local overlays.
use super::*;

impl DomainPackages {
    pub fn extension_targets(&self, caller: &str, digest: Option<&str>) -> Result<Value> {
        let (_, _, enabled) = self.enabled_snapshot()?;
        let mut installed = self.installed()?;
        let rows = installed.as_array_mut().expect("installed package list");
        rows.retain(|item| item["id"] != caller);
        for item in rows.iter_mut() {
            // The public package inventory does not expose operator review history.
            if let Some(fields) = item.as_object_mut() {
                fields.remove("installation");
                fields.remove("activation");
            }
            let current = enabled
                .iter()
                .find(|(_, e)| item["digest"] == e.package.digest)
                .map(|(_, e)| e.package.as_ref());
            let active = current.is_some();
            item["active"] = json!(active);
            if let Some(package) = current
                && let Some(binding) = home(package)
                && let Some(page) = package
                    .contributions
                    .iter()
                    .find(|p| p.id == binding.contribution)
            {
                item["title"] = json!(page.title);
            }
            if let Some(target) = digest.filter(|d| item["digest"] == *d) {
                let id = item["id"].as_str().unwrap_or_default();
                let bytes = self.release_source(id, target)?;
                let package = Package::read(&bytes, Some(&self.root))?;
                let read = |key: &str| -> Option<Value> {
                    serde_json::from_slice(package.files.get(key)?).ok()
                };
                // These two optional SDK files are expressly for public distribution.
                let signature =
                    package.signature_report(self.release_trust.keys(id, &self.trusted_keys()?));
                // A change to the package starts from an exact commit, not from an address.
                let source = declared_source(&package).filter(|s| {
                    signature.status == "trusted" && s["commit"].is_string() && valid_source(s, id)
                });
                let catalog = package
                    .sources
                    .iter()
                    .filter(|s| {
                        matches!(
                            s.r#type.as_str(),
                            "workflow"
                                | "standard"
                                | "role"
                                | "agent"
                                | "capability"
                                | "tool"
                                | "skill"
                                | "spec"
                                | "delivery_type"
                        )
                    })
                    .map(|s| json!({"type": s.r#type, "id": s.id, "name": s.name}))
                    .collect::<Vec<_>>();
                let businesses = if package.manifest.businesses.is_empty() {
                    read("ui/web/devdesk-businesses.json")
                        .filter(Value::is_array)
                        .unwrap_or_else(|| json!([]))
                } else {
                    json!(package.manifest.businesses)
                };
                let services = package
                    .manifest
                    .services
                    .iter()
                    .cloned()
                    .map(|mut s| {
                        for key in [
                            "operations",
                            "handler",
                            "materials",
                            "resources",
                            "dependencies",
                        ] {
                            s.as_object_mut().unwrap().remove(key);
                        }
                        s
                    })
                    .collect::<Vec<_>>();
                return Ok(json!({
                    "id": id, "digest": package.digest, "version": package.manifest.version,
                    "active": active, "signature":signature.status, "source":source,
                    "businesses":businesses, "services":services, "catalog":catalog,
                    "default_workflow":package.defaults["workflow_ref"],
                    "default_standard":package.defaults["standard_ref"]
                }));
            }
        }
        require(digest.is_none(), "目标包已卸载，请重新选择并复核基线")?;
        Ok(installed)
    }
}

/// Where the package says it comes from: its manifest, or the public file of an older one.
pub(super) fn declared_source(package: &Package) -> Option<Value> {
    package
        .manifest
        .source
        .clone()
        .or_else(|| serde_json::from_slice(package.files.get("ui/web/devdesk-source.json")?).ok())
}

/// A repository alone names where to repair the package. Anything more describes one exact
/// revision and has to be complete.
pub(super) fn valid_source(source: &Value, id: &str) -> bool {
    let field = |k: &str| source[k].as_str().unwrap_or_default();
    let safe = |s: &str| {
        !matches!(s, "" | "." | "..")
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    let repo = field("repository");
    let path = field("package_path");
    let commit = field("commit");
    let named = repo.split('/').count() == 2 && repo.split('/').all(safe);
    if source.as_object().is_some_and(|fields| fields.len() == 1) {
        return named;
    }
    named
        && safe(field("engineering"))
        && (path == "." || path.split('/').all(safe))
        && matches!(commit.len(), 40 | 64)
        && commit.bytes().all(|b| b.is_ascii_hexdigit())
        && (source["blueprint"].is_null() && source["confirmation"].is_null()
            || source["blueprint"]["domain"] == id
                && source["blueprint"]["items"].is_array()
                && !field("confirmation").trim().is_empty())
}

pub(super) fn home(package: &Package) -> Option<&Binding> {
    package
        .manifest
        .ui
        .as_ref()?
        .targets
        .iter()
        .flat_map(|t| &t.bindings)
        .find(|b| b.home)
}

impl Package {
    // Package upgrades are unrestricted as long as the domain identity matches;
    // concept integer versions are validated in `Package::read`.
    pub(super) fn validate_upgrade(
        &self,
        prior: &Package,
        _approved: Option<&Value>,
    ) -> Result<()> {
        require(
            self.manifest.id == prior.manifest.id,
            "升级目标领域标识不匹配",
        )
    }
}

impl DomainPackages {
    pub fn check_business_successor(&self, change: &Value, bytes: &[u8]) -> Result<()> {
        let original = self.release_source(
            change["domain"].as_str().unwrap_or_default(),
            change["digest"].as_str().unwrap_or_default(),
        )?;
        let before = Package::read(&original, Some(&self.root))?;
        Package::read(bytes, Some(&self.root))?.validate_upgrade(&before, Some(change))
    }
}
