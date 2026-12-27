//! The packages a release or a launcher supplies with this Host, compared with
//! the ones the data set has enabled. "Built-in" means exactly that: the package
//! id is among the supplied archives. A package that was installed any other way
//! is never read, reported or changed here.
//!
//! Work that already started keeps the configuration it froze: enabling a newer
//! package adds revisions to a project, it does not remove the older ones.
use super::*;
use std::cmp::Ordering;

#[derive(Clone)]
pub(super) struct Supplied {
    id: String,
    version: String,
    digest: String,
    path: PathBuf,
}

/// `1.2.10` > `1.2.9`, and a pre-release (`1.3.0-rc1`) comes before its release.
/// `None` when a version is not written that way: such versions have no order,
/// so nothing is upgraded on their account.
fn compare(left: &str, right: &str) -> Option<Ordering> {
    let parse = |version: &str| -> Option<(Vec<u64>, Option<String>)> {
        let (numbers, pre) = match version.split_once('-') {
            Some((numbers, pre)) => (numbers, Some(pre.to_owned())),
            None => (version, None),
        };
        let mut parts = numbers
            .split('.')
            .map(|part| part.parse().ok())
            .collect::<Option<Vec<u64>>>()?;
        while parts.last() == Some(&0) {
            parts.pop();
        }
        Some((parts, pre))
    };
    let ((left, left_pre), (right, right_pre)) = (parse(left)?, parse(right)?);
    Some(left.cmp(&right).then(match (left_pre, right_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => a.cmp(&b),
    }))
}

impl DomainPackages {
    /// Registers the archives in `directory` as this Host's built-in packages.
    /// When several versions of one package lie there, the newest counts.
    pub fn supply_builtin(&self, directory: &Path) -> Result<()> {
        let unreadable = |error: std::io::Error| {
            err(
                "builtin_packages_unavailable",
                format!("无法读取内置领域包目录 {}：{error}", directory.display()),
            )
        };
        let mut supplied: BTreeMap<String, Supplied> = BTreeMap::new();
        for entry in std::fs::read_dir(directory).map_err(unreadable)? {
            let path = entry.map_err(unreadable)?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("zip") {
                continue;
            }
            let package =
                Package::read(&std::fs::read(&path).map_err(unreadable)?, None).map_err(|e| {
                    err(
                        "builtin_packages_unavailable",
                        format!("内置领域包 {} 无效：{}", path.display(), e.message),
                    )
                })?;
            let item = Supplied {
                id: package.manifest.id.clone(),
                version: package.manifest.version.clone(),
                digest: package.digest.clone(),
                path,
            };
            let newer = match supplied.get(&item.id) {
                None => true,
                Some(known) => match compare(&item.version, &known.version) {
                    Some(order) => order == Ordering::Greater,
                    None => {
                        return Err(err(
                            "builtin_packages_unavailable",
                            format!("{} 有多份内置包，版本号无法比较", item.id),
                        ));
                    }
                },
            };
            if newer {
                supplied.insert(item.id.clone(), item);
            }
        }
        *self.builtin.write().unwrap_or_else(|e| e.into_inner()) = supplied.into_values().collect();
        Ok(())
    }

    /// One row per supplied package:
    /// - `current`: the supplied archive is the enabled one;
    /// - `outdated`: an older version is enabled;
    /// - `rebuilt`: the same version with other content is enabled, as after an edit
    ///   of the package's source;
    /// - `ahead`: a newer version is enabled than this Host brings;
    /// - `incomparable`: the two version numbers have no order;
    /// - `not_enabled`: the data set has not used this package yet;
    /// - `unloaded`: the operator turned this package off or deleted it.
    pub fn builtin_status(&self) -> Result<Vec<Value>> {
        let supplied = self
            .builtin
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let (_, _, enabled) = self.enabled_snapshot()?;
        let unloaded = self.unloaded()?;
        Ok(supplied
            .iter()
            .map(|item| {
                let active = enabled
                    .iter()
                    .find(|(id, _)| *id == item.id)
                    .map(|(_, entry)| (&entry.package.manifest.version, &entry.package.digest));
                let state = match active {
                    None if unloaded.contains(&item.id) => "unloaded",
                    None => "not_enabled",
                    Some((_, digest)) if *digest == item.digest => "current",
                    Some((version, _)) => match compare(version, &item.version) {
                        None => "incomparable",
                        Some(Ordering::Less) => "outdated",
                        Some(Ordering::Equal) => "rebuilt",
                        Some(Ordering::Greater) => "ahead",
                    },
                };
                json!({"id":item.id,"state":state,
                    "enabled_version":active.map(|(version, _)| version),
                    "enabled_digest":active.map(|(_, digest)| digest),
                    "supplied_version":item.version,"supplied_digest":item.digest})
            })
            .collect())
    }

    fn unloaded(&self) -> Result<BTreeSet<String>> {
        let db = self.registry_connection()?;
        let mut query = db
            .prepare("SELECT domain_id FROM unloaded_domains")
            .map_err(storage)?;
        query
            .query_map([], |row| row.get(0))
            .map_err(storage)?
            .collect::<rusqlite::Result<_>>()
            .map_err(storage)
    }

    /// Installs and enables what this Host brings: a newer version, the same version
    /// with other content, and a package the data set has not used yet. Nothing is
    /// downgraded, and a package the operator turned off stays off.
    /// A package that cannot be enabled keeps running at its version: its row
    /// becomes `failed` with the reason, and the others still go ahead.
    pub fn enable_supplied(
        &self,
        prepare: impl Fn(Vec<String>) -> Result<()>,
    ) -> Result<Vec<Value>> {
        let paths: BTreeMap<String, PathBuf> = self
            .builtin
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|item| (item.id.clone(), item.path.clone()))
            .collect();
        let mut rows = self.builtin_status()?;
        for row in rows.iter_mut().filter(|row| {
            matches!(
                row["state"].as_str(),
                Some("outdated" | "rebuilt" | "not_enabled")
            )
        }) {
            let id = row["id"].as_str().unwrap_or_default().to_owned();
            let outcome = (|| {
                let bytes = std::fs::read(&paths[&id]).map_err(storage)?;
                let installed = self.install(&bytes)?;
                require(
                    installed["digest"] == row["supplied_digest"],
                    "内置领域包在启动过程中被改动",
                )?;
                let enabled = self.enabled_domain_epochs()?;
                let epoch = match enabled.into_iter().find(|(domain, _)| *domain == id) {
                    Some((_, epoch)) => epoch,
                    None => self.epoch()?,
                };
                self.enable_builtin(
                    installed["digest"].as_str().unwrap_or_default(),
                    epoch,
                    &prepare,
                )
            })();
            match outcome {
                Ok(epoch) => {
                    row["previous_version"] = row["enabled_version"].clone();
                    row["previous_digest"] = row["enabled_digest"].clone();
                    // An activation receipt must identify what can actually be
                    // used, including after carry-over of project bindings.
                    let current = self
                        .builtin_status()?
                        .into_iter()
                        .find(|entry| entry["id"] == id)
                        .ok_or_else(|| err("storage", "启用后找不到内置领域包"))?;
                    require(
                        current["enabled_digest"] == row["supplied_digest"],
                        "内置领域包启用后读回摘要不匹配",
                    )?;
                    row["enabled_version"] = current["enabled_version"].clone();
                    row["enabled_digest"] = current["enabled_digest"].clone();
                    row["state"] = json!("enabled");
                    row["epoch"] = json!(epoch);
                }
                Err(error) => {
                    row["state"] = json!("failed");
                    row["code"] = json!(error.code);
                    row["reason"] = json!(error.message);
                }
            }
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::archive;
    use super::*;

    fn package(id: &str, version: &str, note: &str) -> Vec<u8> {
        archive(
            json!({"format":2,"id":id,"version":version,"domain_protocol":3,
                "description":note,"requires":{}}),
            &[],
        )
    }

    fn enable(packages: &DomainPackages, bytes: &[u8]) -> String {
        let digest = packages.install(bytes).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_owned();
        packages
            .activate(&digest, packages.epoch().unwrap(), |_| Ok(()), |_| Ok(()))
            .unwrap();
        digest
    }

    fn supply(root: &Path, archives: &[(&str, Vec<u8>)]) -> PathBuf {
        let dir = root.join("supplied");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        for (name, bytes) in archives {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        dir
    }

    fn states(rows: &[Value]) -> Vec<(&str, &str)> {
        rows.iter()
            .map(|r| (r["id"].as_str().unwrap(), r["state"].as_str().unwrap()))
            .collect()
    }

    #[test]
    fn versions_are_ordered_as_numbers_and_a_pre_release_comes_first() {
        assert_eq!(compare("0.6.9", "0.6.10"), Some(Ordering::Less));
        assert_eq!(compare("1.0", "1.0.0"), Some(Ordering::Equal));
        assert_eq!(compare("1.3.0-rc1", "1.3.0"), Some(Ordering::Less));
        assert_eq!(compare("nightly", "1.0.0"), None);
    }

    #[test]
    fn supplied_packages_are_enabled_without_a_downgrade_and_the_primary_domain_stays() {
        let root = tempfile::tempdir().unwrap();
        let packages = DomainPackages::open(root.path(), root.path()).unwrap();
        let old = enable(&packages, &package("orders", "1.2.9", ""));
        enable(&packages, &package("ledger", "2.0.0", ""));
        enable(&packages, &package("notes", "1.0.0", "a"));
        // Installed by the operator from elsewhere, and the primary domain.
        let foreign = enable(&packages, &package("customer", "0.1.0", ""));
        let before = packages.status().unwrap();
        let dir = supply(
            root.path(),
            &[
                ("orders-1.2.9.zip", package("orders", "1.2.9", "")),
                ("orders-1.2.10.zip", package("orders", "1.2.10", "")),
                ("ledger.zip", package("ledger", "1.9.0", "")),
                ("notes.zip", package("notes", "1.0.0", "b")),
                ("unused.zip", package("unused", "1.0.0", "")),
                ("README.txt", b"not a package".to_vec()),
            ],
        );
        packages.supply_builtin(&dir).unwrap();
        let expected = [
            ("ledger", "ahead"),
            ("notes", "rebuilt"),
            ("orders", "outdated"),
            ("unused", "not_enabled"),
        ];
        assert_eq!(states(&packages.builtin_status().unwrap()), expected);
        assert_eq!(
            packages.status().unwrap(),
            before,
            "a report changes nothing"
        );

        let rows = packages.enable_supplied(|_| Ok(())).unwrap();
        assert_eq!(
            states(&rows),
            [
                ("ledger", "ahead"),
                ("notes", "enabled"),
                ("orders", "enabled"),
                ("unused", "enabled")
            ]
        );
        let after = packages.status().unwrap();
        let version = |id: &str| {
            after["domains"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["id"] == id)
                .map(|d| d["version"].clone())
        };
        assert_eq!(version("orders"), Some(json!("1.2.10")));
        assert_eq!(version("ledger"), Some(json!("2.0.0")));
        assert_eq!(version("unused"), Some(json!("1.0.0")));
        let content = |id: &str, digest: &Value| {
            after["domains"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["id"] == id && d["digest"] == *digest)
        };
        assert!(
            content("notes", &rows[1]["supplied_digest"]),
            "the same version with other content is loaded: {after}"
        );
        assert_eq!(
            after["active"]["id"], "customer",
            "the primary domain stays"
        );
        assert_eq!(after["active"]["digest"], foreign.as_str());
        // The replaced archive stays installed: requests that began on it still run its code.
        assert!(packages.release_source("orders", &old).is_ok());

        // The same start again finds nothing to do, also after a restart.
        drop(packages);
        let packages = DomainPackages::open(root.path(), root.path()).unwrap();
        packages.supply_builtin(&dir).unwrap();
        let epoch = packages.epoch().unwrap();
        packages.enable_supplied(|_| Ok(())).unwrap();
        assert_eq!(packages.epoch().unwrap(), epoch);
        assert_eq!(
            packages.status().unwrap()["active"]["id"],
            "customer",
            "the primary domain is saved"
        );
    }

    #[test]
    fn a_package_the_operator_unloaded_stays_off_until_it_is_activated_again() {
        let root = tempfile::tempdir().unwrap();
        let dir = supply(
            root.path(),
            &[
                ("notes.zip", package("notes", "1.0.0", "")),
                ("orders.zip", package("orders", "1.0.0", "")),
            ],
        );
        let start = || {
            let packages = DomainPackages::open(root.path(), root.path()).unwrap();
            packages.supply_builtin(&dir).unwrap();
            let rows = packages.enable_supplied(|_| Ok(())).unwrap();
            (packages, rows)
        };
        let (packages, rows) = start();
        assert_eq!(states(&rows), [("notes", "enabled"), ("orders", "enabled")]);
        let digest = |at: usize| rows[at]["supplied_digest"].as_str().unwrap();
        // One is unloaded and the other is deleted from the list.
        for (at, delete) in [(0, false), (1, true)] {
            packages
                .deactivate(digest(at), packages.epoch().unwrap(), delete, |_| Ok(()))
                .unwrap();
        }
        drop(packages);
        let off = [("notes", "unloaded"), ("orders", "unloaded")];
        let (packages, found) = start();
        assert_eq!(states(&found), off);
        // Newer content is no reason to load it again either.
        std::fs::write(dir.join("notes.zip"), package("notes", "1.1.0", "")).unwrap();
        drop(packages);
        let (packages, found) = start();
        assert_eq!(states(&found), off);
        packages
            .activate(digest(0), packages.epoch().unwrap(), |_| Ok(()), |_| Ok(()))
            .unwrap();
        drop(packages);
        let (_, found) = start();
        assert_eq!(
            states(&found),
            [("notes", "enabled"), ("orders", "unloaded")]
        );
        assert_eq!(found[0]["previous_version"], "1.0.0", "{found:?}");
        assert_eq!(found[0]["previous_digest"], digest(0));
        assert_eq!(found[0]["enabled_version"], "1.1.0");
        assert_eq!(found[0]["enabled_digest"], found[0]["supplied_digest"]);
    }

    #[test]
    fn a_package_that_cannot_be_enabled_keeps_its_version_and_does_not_stop_the_others() {
        let root = tempfile::tempdir().unwrap();
        let packages = DomainPackages::open(root.path(), root.path()).unwrap();
        enable(&packages, &package("orders", "1.0.0", ""));
        enable(&packages, &package("ledger", "1.0.0", ""));
        // An approved release of `ledger` is being switched by its own workflow.
        packages.release_gate("ledger", "approved", None).unwrap();
        let dir = supply(
            root.path(),
            &[
                ("a.zip", package("ledger", "1.1.0", "")),
                ("b.zip", package("orders", "1.1.0", "")),
            ],
        );
        packages.supply_builtin(&dir).unwrap();
        let rows = packages.enable_supplied(|_| Ok(())).unwrap();
        assert_eq!(states(&rows), [("ledger", "failed"), ("orders", "enabled")]);
        assert_eq!(rows[0]["code"], "domain_busy");
        assert!(!rows[0]["reason"].as_str().unwrap().is_empty());
        assert_eq!(
            states(&packages.builtin_status().unwrap()),
            [("ledger", "outdated"), ("orders", "current")]
        );
    }

    #[test]
    fn a_missing_directory_or_a_broken_archive_is_named() {
        let root = tempfile::tempdir().unwrap();
        let packages = DomainPackages::open(root.path(), root.path()).unwrap();
        let missing = packages
            .supply_builtin(&root.path().join("nowhere"))
            .unwrap_err();
        assert_eq!(missing.code, "builtin_packages_unavailable");
        assert!(missing.message.contains("nowhere"));
        let dir = supply(root.path(), &[("broken.zip", b"zip".to_vec())]);
        let broken = packages.supply_builtin(&dir).unwrap_err();
        assert!(broken.message.contains("broken.zip"), "{}", broken.message);
        assert!(packages.builtin_status().unwrap().is_empty());
    }
}
