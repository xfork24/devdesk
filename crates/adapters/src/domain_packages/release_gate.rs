//! Durable admission control for a managed package switch. All mutating
//! checks run under the domain lease, so installing a fence drains callers
//! that already checked the old state before the snapshot is compared.
use super::*;

impl DomainPackages {
    fn active_gate(&self, domain: &str) -> Result<Option<(String, Option<String>)>> {
        self.registry_connection()?
            .query_row(
                "SELECT release,pilot FROM domain_release_gate WHERE domain=?",
                [domain],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(storage)
    }

    pub fn is_release_pilot(&self, domain: &str, release: &str, project: &str) -> Result<bool> {
        Ok(self
            .active_gate(domain)?
            .is_some_and(|(id, target)| id == release && target.as_deref() == Some(project)))
    }

    pub fn release_gate(&self, domain: &str, release: &str, pilot: Option<&str>) -> Result<()> {
        if self
            .active_gate(domain)?
            .is_some_and(|(id, project)| id == release && project.as_deref() == pilot)
        {
            return Ok(());
        }
        let slot = self.slot(domain);
        let _lease = self.write_slot(&slot)?;
        let changed = self
            .registry_connection()?
            .execute(
                "INSERT INTO domain_release_gate(domain,release,pilot) VALUES(?1,?2,?3)
             ON CONFLICT(domain) DO UPDATE SET pilot=excluded.pilot
             WHERE domain_release_gate.release=excluded.release",
                params![domain, release, pilot],
            )
            .map_err(storage)?;
        require(changed == 1, "此领域已有未完成的发布任务")
    }

    pub fn finish_release(&self, domain: &str, release: &str) -> Result<()> {
        if !self
            .active_gate(domain)?
            .is_some_and(|(id, _)| id == release)
        {
            return Ok(());
        }
        self.registry_connection()?
            .execute(
                "DELETE FROM domain_release_gate WHERE domain=? AND release=?",
                params![domain, release],
            )
            .map_err(storage)?;
        Ok(())
    }

    /// An error belonging to an old job cannot fence a later generation.
    pub fn suspend_release(&self, domain: &str, release: &str) -> Result<()> {
        let slot = self.slot(domain);
        let _lease = self.write_slot(&slot)?;
        self.registry_connection()?
            .execute(
                "UPDATE domain_release_gate SET pilot=NULL WHERE domain=? AND release=?",
                params![domain, release],
            )
            .map_err(storage)?;
        Ok(())
    }

    pub fn require_admission(
        &self,
        domain: &str,
        pilot: Option<&str>,
        release: Option<&str>,
    ) -> Result<()> {
        match self.active_gate(domain)? {
            None if release.is_none() => Ok(()),
            Some((owner, permitted))
                if release == Some(owner.as_str())
                    || (release.is_none() && pilot.is_some() && permitted.as_deref() == pilot) =>
            {
                Ok(())
            }
            _ => Err(err(
                "domain_busy",
                "正在切换领域版本，仅批准的试点项目可以接单。请在首单交接完成后重试。",
            )),
        }
    }

    pub fn require_project_admission(&self, project: &str, allow_pilot: bool) -> Result<()> {
        if let Some(domain) = self.project_domain(project)? {
            self.require_admission(&domain, allow_pilot.then_some(project), None)?;
        }
        Ok(())
    }

    /// Used by the trusted builder only. An archive is selected by the exact
    /// active identity already included in the impact snapshot, never a path.
    pub fn release_source(&self, domain: &str, digest: &str) -> Result<Vec<u8>> {
        let bytes = {
            let db = self.registry_connection()?;
            let found: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM domain_packages WHERE id=?1 AND digest=?2)",
                    params![domain, digest],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            require(found, "历史包身份不符")?;
            registered_archive(&db, &self.root, digest)?
        };
        let package = Package::read(&bytes, Some(&self.root))?;
        require(
            package.digest == digest && package.manifest.id == domain,
            "历史包身份不符",
        )?;
        Ok(bytes)
    }

    /// The restricted migration path permits additive versioned entities and
    /// source revisions. Neither a previous definition nor a runtime may change.
    pub fn check_release_successor(&self, domain: &str, prior: &str, bytes: &[u8]) -> Result<()> {
        let previous = Package::read(&self.release_source(domain, prior)?, Some(&self.root))?;
        let next = Package::read(bytes, Some(&self.root))?;
        if next.manifest.upgrade.is_some() || !previous.manifest.businesses.is_empty() {
            let keys = self.trusted_keys()?;
            require(
                [&previous, &next].iter().all(|p| {
                    p.signature_report(self.release_trust.keys(domain, &keys))
                        .status
                        == "trusted"
                }),
                "服务升级要求原包与候选均为可信签名",
            )?;
            return next.service_successor(&previous, None);
        }
        require(
            next.manifest.id == domain
                && next.manifest.version != previous.manifest.version
                && next.manifest.runtime.is_none()
                && previous.manifest.runtime.is_none()
                && next.manifest.extensions.is_empty()
                && previous.manifest.extensions.is_empty()
                && next.manifest.requires.extensions.is_empty()
                && previous.manifest.requires.extensions.is_empty()
                && next.manifest.entity_types == previous.manifest.entity_types,
            "仅支持同一领域、无额外运行端的兼容升级",
        )?;
        let path = previous
            .manifest
            .entity_types
            .as_deref()
            .ok_or_else(|| err("invalid_configuration", "旧包无工作对象契约"))?;
        let contracts = |p: &Package| -> Result<BTreeMap<String, Value>> {
            serde_json::from_slice(
                p.files
                    .get(path)
                    .ok_or_else(|| err("invalid_configuration", "缺少对象契约"))?,
            )
            .map_err(storage)
        };
        let prior = contracts(&previous)?;
        let candidate = contracts(&next)?;
        require(
            !prior.is_empty()
                && prior
                    .iter()
                    .all(|(key, value)| candidate.get(key) == Some(value))
                && previous.manifest.files.iter().all(|(name, hash)| {
                    name == path
                        || name.starts_with("ui/")
                        || matches!(
                            name.as_str(),
                            "configurations/defaults.json"
                                | "configurations/manifest.json"
                                | "configurations/usage.json"
                        )
                        || next.manifest.files.get(name) == Some(hash)
                }),
            "升级未保留原有对象、规范或流程定义，请先验证迁移与回退",
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn release_gate_drains_admitted_work_and_survives_reopen() -> Result<()> {
        let root = tempfile::tempdir().unwrap();
        let domain = "report-test";
        {
            let packages = DomainPackages::open(root.path(), root.path())?;
            let slot = packages.slot(domain);
            let admitted = packages.read_slot(&slot)?;
            packages.require_admission(domain, Some("old"), None)?;
            let (tx, rx) = mpsc::channel();
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    tx.send(false).unwrap();
                    packages.release_gate(domain, "approved", None).unwrap();
                    tx.send(true).unwrap();
                });
                assert!(!rx.recv().unwrap());
                assert_eq!(
                    rx.recv_timeout(Duration::from_millis(80)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                );
                drop(admitted);
                assert!(rx.recv_timeout(Duration::from_secs(5)).unwrap());
            });
            assert!(
                packages
                    .require_admission(domain, Some("old"), None)
                    .is_err()
            );
            packages.require_admission("unrelated", Some("other"), None)?;
            packages.release_gate(domain, "approved", Some("pilot"))?;
        }
        let packages = DomainPackages::open(root.path(), root.path())?;
        packages.require_admission(domain, Some("pilot"), None)?;
        assert!(packages.release_gate(domain, "competing", None).is_err());
        packages.finish_release(domain, "competing")?;
        assert!(
            packages
                .require_admission(domain, Some("old"), None)
                .is_err()
        );
        packages.suspend_release(domain, "approved")?;
        assert!(
            packages
                .require_admission(domain, Some("pilot"), None)
                .is_err()
        );
        packages.finish_release(domain, "approved")?;
        packages.require_admission(domain, Some("old"), None)
    }
}
