//! A read-only operator view of every enabled domain's services: which package
//! version offers them, whether each is internal, what it depends on and which
//! projects are bound to that package. Public contracts stay as `service.list`
//! returns them; this view adds the fields an operator needs to audit them.
use super::*;

/// One service of a package manifest, with the fields that decide who may
/// reach it and what it reaches. `contract` is the whole declaration; the Host
/// reduces it to what callers may read before it answers.
pub(super) fn service_row(service: &Value) -> Value {
    json!({
        "id": service["id"],
        "version": service["version"],
        "title": service["title"],
        "modes": service["modes"],
        "internal": service["internal"] == true,
        "catalog": service["catalog"] == true,
        "delegation_entry": service["delegation_entry"],
        "dependencies": service["dependencies"].as_array().cloned().unwrap_or_default(),
        "operations": service["operations"]
            .as_object()
            .map(|ops| ops.keys().cloned().collect::<Vec<_>>())
            .unwrap_or_default(),
        "materials": service["materials"].as_array().cloned().unwrap_or_default(),
        "contract": service,
    })
}

impl DomainPackages {
    pub fn services_overview(&self) -> Result<Value> {
        let (_, primary, enabled) = self.enabled_snapshot()?;
        // The registry connection is a mutex: read every binding, then release it
        // before the per-domain release gate takes it again.
        let bindings = {
            let db = self.registry_connection()?;
            let mut bound = db
                .prepare(
                    "SELECT d.project, d.digest, coalesce(p.id, '') FROM domain_projects d
                     LEFT JOIN domain_package_identities p ON p.digest=d.digest
                     ORDER BY d.project",
                )
                .map_err(storage)?;
            bound
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?
        };
        let mut domains = Vec::new();
        for (id, entry) in &enabled {
            let package = entry.package.as_ref();
            let gate = self.active_gate(id)?;
            let projects: Vec<Value> = bindings
                .iter()
                .filter(|(_, digest, domain)| digest == &package.digest || domain == id)
                .map(|(project, digest, _)| {
                    json!({
                        "project_id": project,
                        "digest": digest,
                        "current": digest == &package.digest,
                        "pilot": gate.as_ref().and_then(|(_, pilot)| pilot.as_deref()) == Some(project),
                    })
                })
                .collect();
            domains.push(json!({
                "domain": id,
                "primary": primary.as_deref() == Some(id),
                "package": {"id": package.manifest.id, "version": package.manifest.version,
                    "digest": package.digest, "title": package.manifest.title,
                    "description": package.manifest.description},
                "release": gate.map(|(release, pilot)| json!({"release": release, "pilot": pilot})),
                "businesses": package.manifest.businesses,
                "services": package.manifest.services.iter().map(service_row).collect::<Vec<_>>(),
                "projects": projects,
            }));
        }
        Ok(json!({ "domains": domains }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_row_keeps_visibility_dependencies_and_operation_names() {
        let row = service_row(&json!({
            "id": "acme.plan", "version": 2, "title": "计划", "modes": ["none"],
            "internal": true, "handler": "acme.plan", "input_schema": {"type": "object"},
            "dependencies": [{"service": "acme.lookup", "version": 1}],
            "operations": {"state_get": {"kind": "query", "target": "acme.state:1"}}
        }));
        assert_eq!(row["internal"], true);
        assert_eq!(row["catalog"], false);
        assert_eq!(row["dependencies"][0]["service"], "acme.lookup");
        assert_eq!(row["operations"], json!(["state_get"]));
        assert!(row.get("handler").is_none() && row.get("input_schema").is_none());
        let public = service_row(&json!({"id": "acme.open", "version": 1}));
        assert_eq!(public["internal"], false);
        assert_eq!(public["dependencies"], json!([]));
    }
}
