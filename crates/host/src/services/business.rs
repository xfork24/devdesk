//! Business-wide caller credentials. One `service.grant` may cover several published external
//! services of the same business in one project, so an L3 application holds one token for
//! the group instead of one per service. Each covered service keeps its own scope, owner and
//! request history; the grant only lists the extra scopes it admits.
use super::*;

/// Most services one grant may cover besides its own.
pub(super) const MAX_SERVICES: usize = 64;

/// Scope hashes for `list` (`[{service, version}]`), with the normalized list. Every entry must
/// be a published, external service of the project's current package and belong to one
/// business together with the grant's own service.
pub(super) fn scopes(
    tx: &Tx<'_>,
    w: &Workspace,
    p: &Value,
    digest: &str,
    list: &Value,
) -> Result<(Vec<String>, Vec<Value>)> {
    let wanted = requested(list)?;
    let project = text(p, "project_id")?;
    let primary = (
        text(p, "service")?.to_owned(),
        p["version"].as_u64().ok_or_else(invalid)?,
    );
    let packages = w.domain_packages()?;
    let (current, _, services) = packages.service_catalog(project)?;
    require(current == digest, "领域包已变化，请重新签发")?;
    // The package-authored, public business list (manifest `businesses`, or the SDK's
    // `ui/web/devdesk-businesses.json`). An empty caller filters nothing out.
    let businesses = packages.extension_targets("", Some(digest))?["businesses"].clone();
    require(
        same_business(&businesses, &primary, &wanted),
        "所列服务必须与本服务属于同一业务",
    )?;
    let mut keys = Vec::with_capacity(wanted.len());
    for (service, version) in &wanted {
        let def = services
            .iter()
            .find(|s| s["id"] == service.as_str() && s["version"] == *version)
            .ok_or_else(denied)?;
        require(
            def["internal"] != true && def["handler"].is_string(),
            "只能覆盖对外服务",
        )?;
        let key = scope(&json!({"project_id":project,"service":service,"version":version}))?;
        require(
            tx.get("published", &key)?.is_some_and(|d| d == digest),
            "所列服务须先发布当前版本",
        )?;
        keys.push(key);
    }
    let normalized = wanted
        .iter()
        .map(|(service, version)| json!({"service":service,"version":version}))
        .collect();
    Ok((keys, normalized))
}

/// Parses and de-duplicates `[{service, version}]`, keeping the caller's order.
pub(super) fn requested(list: &Value) -> Result<Vec<(String, u64)>> {
    let items = list
        .as_array()
        .filter(|items| !items.is_empty() && items.len() <= MAX_SERVICES)
        .ok_or_else(invalid)?;
    let mut out: Vec<(String, u64)> = Vec::with_capacity(items.len());
    for item in items {
        let entry = (
            text(item, "service")?.to_owned(),
            item["version"].as_u64().ok_or_else(invalid)?,
        );
        if !out.contains(&entry) {
            out.push(entry);
        }
    }
    Ok(out)
}

/// True when one business lists the primary service and every wanted one.
pub(super) fn same_business(
    businesses: &Value,
    primary: &(String, u64),
    wanted: &[(String, u64)],
) -> bool {
    let lists = |b: &Value, (id, version): &(String, u64)| {
        b["services"].as_array().is_some_and(|services| {
            services
                .iter()
                .any(|s| s["id"] == id.as_str() && s["version"] == *version)
        })
    };
    businesses.as_array().is_some_and(|all| {
        all.iter()
            .any(|b| lists(b, primary) && wanted.iter().all(|w| lists(b, w)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(id: &str, version: u64) -> (String, u64) {
        (id.to_owned(), version)
    }

    #[test]
    fn only_services_listed_by_one_business_together_are_accepted() {
        let businesses = json!([
            {"id":"daily","title":"日报","services":[{"id":"a.report","version":1},{"id":"a.review","version":2}]},
            {"id":"other","title":"其他","services":[{"id":"a.audit","version":1}]}
        ]);
        let primary = pair("a.report", 1);
        assert!(same_business(&businesses, &primary, &[pair("a.review", 2)]));
        assert!(!same_business(
            &businesses,
            &primary,
            &[pair("a.review", 1)]
        ));
        assert!(!same_business(&businesses, &primary, &[pair("a.audit", 1)]));
        assert!(!same_business(
            &businesses,
            &pair("a.missing", 1),
            &[pair("a.review", 2)]
        ));
        assert!(!same_business(&json!([]), &primary, &[]));
    }

    #[test]
    fn the_requested_list_is_bounded_and_deduplicated() -> Result<()> {
        let list = json!([{"service":"a","version":1},{"service":"a","version":1},{"service":"b","version":2}]);
        assert_eq!(requested(&list)?, vec![pair("a", 1), pair("b", 2)]);
        assert!(requested(&json!([])).is_err());
        assert!(requested(&json!([{"service":"a"}])).is_err());
        assert!(requested(&json!([{"service":"","version":1}])).is_err());
        let many: Vec<Value> = (0..=MAX_SERVICES)
            .map(|n| json!({"service":format!("s{n}"),"version":1}))
            .collect();
        assert!(requested(&json!(many)).is_err());
        Ok(())
    }
}
