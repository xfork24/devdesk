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
                let source = package
                    .manifest
                    .source
                    .clone()
                    .or_else(|| read("ui/web/devdesk-source.json"))
                    .filter(|s| signature.status == "trusted" && valid_source(s, id));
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
    repo.split('/').count() == 2
        && repo.split('/').all(safe)
        && safe(field("engineering"))
        && (path == "." || path.split('/').all(safe))
        && matches!(commit.len(), 40 | 64)
        && commit.bytes().all(|b| b.is_ascii_hexdigit())
        && (source["blueprint"].is_null() && source["confirmation"].is_null()
            || source["blueprint"]["domain"] == id
                && source["blueprint"]["items"].is_array()
                && !field("confirmation").trim().is_empty())
}

const UPGRADE: &str = "ui/web/devdesk-upgrade.json";
const BUSINESSES: &str = "ui/web/devdesk-businesses.json";

fn metadata(package: &Package, key: &str) -> Result<Value> {
    package.files.get(key).map_or(Ok(Value::Null), |bytes| {
        serde_json::from_slice(bytes).map_err(|_| err("invalid_params", "业务索引格式错误"))
    })
}

pub(super) fn numeric_version(raw: &str) -> Result<[u64; 3]> {
    raw.split('.')
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()
        .ok()
        .and_then(|parts| parts.try_into().ok())
        .ok_or_else(|| err("invalid_params", "新增业务需要三段数字版本"))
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
    // With a clean dataset the successor is independently installable. On a
    // running dataset compare inside the same slot lock as the actual swap.
    pub(super) fn validate_upgrade(&self, prior: &Package, approved: Option<&Value>) -> Result<()> {
        // A rollback to the exact previous ZIP remains subject to the
        // lifecycle's normal project and quiescence checks.
        if approved.is_none()
            && prior
                .manifest
                .upgrade
                .as_ref()
                .is_some_and(|u| u["digest"] == self.digest)
        {
            return Ok(());
        }
        if self.manifest.upgrade.is_some() || !prior.manifest.businesses.is_empty() {
            return self.service_successor(prior, approved);
        }
        if approved.is_none()
            && (!self.files.contains_key(UPGRADE)
                || metadata(prior, UPGRADE)?["digest"] == self.digest)
        {
            return Ok(());
        }
        let upgrade = metadata(self, UPGRADE)?;
        let old = metadata(prior, BUSINESSES)?;
        let previous = old.as_array().map_or(&[][..], Vec::as_slice);
        let candidate = metadata(self, BUSINESSES)?;
        let tabs = candidate
            .as_array()
            .ok_or_else(|| err("invalid_params", "缺少业务清单"))?;
        let first = previous.len().max(usize::from(home(prior).is_some()));
        require(
            upgrade["digest"] == prior.digest
                && self.manifest.id == prior.manifest.id
                && numeric_version(&self.manifest.version)?
                    > numeric_version(&prior.manifest.version)?,
            "升级基线不匹配或版本未递增，请重新核对已有包",
        )?;
        require(
            tabs.len() > first
                && tabs.starts_with(previous)
                && tabs
                    .iter()
                    .map(|b| &b["id"])
                    .filter_map(Value::as_str)
                    .collect::<BTreeSet<_>>()
                    .len()
                    == tabs.len()
                && home(prior).is_none_or(|binding| {
                    home(self).is_some_and(|next| next.contribution == binding.contribution)
                })
                && (first == 0
                    || !previous.is_empty()
                    || tabs[0]["entry"]
                        .as_str()
                        .is_some_and(|entry| prior.files.contains_key(entry)))
                && tabs.iter().all(|b| {
                    b["entry"]
                        .as_str()
                        .is_some_and(|p| self.files.contains_key(p))
                        && b["workflows"].as_array().is_some_and(|refs| {
                            refs.iter().all(|r| {
                                self.sources.iter().any(|s| {
                                    s.r#type == "workflow" && s.id == r.as_str().unwrap_or_default()
                                })
                            })
                        })
                }),
            "请保留原业务、原入口和全部入口流程",
        )?;
        require(
            tabs[first..].iter().any(|b| {
                b["id"] == upgrade["business"]
                    && approved.is_none_or(|change| {
                        change["business"] == b["id"] && change["workflows"] == b["workflows"]
                    })
            }),
            "制品未实现已确认的新增业务和流程",
        )?;
        let sources = self
            .sources
            .iter()
            .map(|s| (&s.id, &s.content_hash))
            .collect::<BTreeMap<_, _>>();
        require(
            prior
                .sources
                .iter()
                .all(|s| sources.get(&s.id).copied() == Some(&s.content_hash))
                && prior.entity_types.iter().all(|(k, v)| {
                    self.entity_types
                        .get(k)
                        .is_some_and(|item| json!(item) == json!(v))
                })
                && prior
                    .manifest
                    .requires
                    .rpc
                    .iter()
                    .all(|name| self.manifest.requires.rpc.contains(name))
                && ["workflow_ref", "goal_entry"].iter().all(|key| {
                    prior
                        .defaults
                        .get(key)
                        .is_none_or(|v| self.defaults.get(key) == Some(v))
                })
                && prior.runtime().is_none_or(|runtime| {
                    self.runtime().is_some_and(|r| {
                        runtime.handlers.iter().all(|(k, v)| {
                            r.handlers
                                .get(k)
                                .is_some_and(|item| json!(item) == json!(v))
                        })
                    })
                }),
            "原目录修订、默认入口、对象、授权声明或处理器契约缺失，请保留并重新构建",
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
