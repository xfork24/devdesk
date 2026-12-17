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

fn contract(mut service: Value) -> Value {
    // The code may change but not permissions or the same-version contract.
    if let Some(fields) = service.as_object_mut() {
        fields.remove("title");
        fields.remove("handler");
    }
    service
}

fn default_contract(defaults: &Value) -> Value {
    let mut defaults = defaults.clone();
    if let Some(authoring) = defaults["authoring"].as_object_mut() {
        authoring.remove("sdk_version");
        authoring.remove("catalog_sha256");
    }
    defaults
}

impl Package {
    pub(super) fn service_successor(
        &self,
        prior: &Package,
        approved: Option<&Value>,
    ) -> Result<()> {
        let next = &self.manifest;
        let old = &prior.manifest;
        let change = next
            .upgrade
            .as_ref()
            .ok_or_else(|| err("invalid_params", "服务升级缺少原包摘要和变更范围"))?;
        let modify = change["intent"] == "modify";
        let target = &change["business"];
        require(
            old.id == next.id
                && self.digest != prior.digest
                && change["digest"] == prior.digest
                && approved.is_none_or(|a| {
                    a["business"] == *target
                        && a["digest"] == prior.digest
                        && a.get("intent").is_none_or(|v| *v == change["intent"])
                })
                && !old.businesses.is_empty()
                && old.businesses.iter().any(|b| b["id"] == *target) == modify
                && next.businesses.len() == old.businesses.len() + usize::from(!modify)
                && old.businesses.iter().zip(&next.businesses).all(|(a, b)| {
                    a == b
                        || (modify
                            && a["id"] == *target
                            && a["id"] == b["id"]
                            && a["entry"] == b["entry"]
                            && a["services"].as_array().into_iter().flatten().all(|s| {
                                b["services"]
                                    .as_array()
                                    .is_some_and(|list| list.contains(s))
                            }))
                })
                && super::extension::home(prior).is_none_or(|home| {
                    super::extension::home(self)
                        .is_some_and(|new| home.contribution == new.contribution)
                }),
            "服务业务标识、变更意图、原基线或既有入口不匹配",
        )?;
        let refs = &next
            .businesses
            .iter()
            .find(|b| b["id"] == *target)
            .ok_or_else(|| err("invalid_params", "候选缺少目标业务"))?["services"];
        let owned = |service: &Value| {
            refs.as_array()
                .is_some_and(|items| items.iter().any(|s| same(service, s)))
        };
        require(
            old.services.iter().all(|a| {
                next.services.iter().any(|b| {
                    same(a, b)
                        && (a == b
                            || (modify
                                && owned(a)
                                && a["handler"].is_string()
                                && b["handler"].is_string()
                                && contract(a.clone()) == contract(b.clone())))
                })
            }) && next
                .services
                .iter()
                .all(|s| owned(s) || old.services.iter().any(|a| a == s)),
            "同版服务契约、权限或无关服务发生变更，请保留原版并另行授权新版本",
        )?;
        let runtime = |m: &Manifest| {
            m.runtime.as_ref().is_some_and(|r| {
                r.entry.ends_with(".mjs")
                    && r.project_connection.is_none()
                    && r.handlers
                        .values()
                        .all(|h| h.core.is_none() && h.entities.is_none())
            }) && m.requires.extensions.is_empty()
                && m.extensions.is_empty()
        };
        require(
            runtime(old)
                && runtime(next)
                && old.requires.handlers == next.requires.handlers
                && old.requires.extensions == next.requires.extensions
                && old.requires.rpc == next.requires.rpc
                && old.integration_templates == next.integration_templates
                && old.entity_types == next.entity_types
                && old
                    .runtime
                    .as_ref()
                    .unwrap()
                    .handlers
                    .iter()
                    .all(|(key, handler)| {
                        next.runtime
                            .as_ref()
                            .unwrap()
                            .handlers
                            .get(key)
                            .is_some_and(|binding| json!(binding) == json!(handler))
                    })
                && prior.entity_types.iter().all(|(key, old)| {
                    self.entity_types
                        .get(key)
                        .is_some_and(|new| json!(old) == json!(new))
                })
                && prior.sources.iter().all(|s| {
                    self.sources
                        .iter()
                        .any(|v| v.id == s.id && v.content_hash == s.content_hash)
                })
                && default_contract(&prior.defaults) == default_contract(&self.defaults)
                && old.files.iter().all(|(name, digest)| {
                    name.starts_with("ui/")
                        || name.starts_with("tests/")
                        || old.runtime.as_ref().is_some_and(|r| name == &r.entry)
                        || Some(name) == old.entity_types.as_ref()
                        || matches!(
                            name.as_str(),
                            "configurations/manifest.json" | "configurations/usage.json"
                        )
                        || next.files.get(name) == Some(digest)
                }),
            "受管服务升级仅允许沙箱处理器，需保留原授权、处理器契约、对象和项目配置",
        )?;
        Ok(())
    }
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
            json!({"id":m.id,"version":m.version,"businesses":m.businesses,"services":m.services,
            "source":m.source,"upgrade":m.upgrade,"requires":m.requires,"has_ui":m.ui.is_some()}),
        )
    }
}
