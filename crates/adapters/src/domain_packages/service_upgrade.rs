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
            json!({"id":m.id,"version":m.version,"businesses":m.businesses,"services":m.services,
            "source":m.source,"upgrade":m.upgrade,"requires":m.requires,"has_ui":m.ui.is_some()}),
        )
    }
}
