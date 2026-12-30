//! Durable admission control for a managed package switch. All mutating
//! checks run under the domain lease, so installing a fence drains callers
//! that already checked the old state before the snapshot is compared.
use super::*;

impl DomainPackages {
    pub(super) fn active_gate(&self, domain: &str) -> Result<Option<(String, Option<String>)>> {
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
    pub(super) fn registered(&self, domain: &str, digest: &str) -> Result<bool> {
        self.registry_connection()?
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM domain_packages WHERE id=?1 AND digest=?2)",
                params![domain, digest],
                |row| row.get(0),
            )
            .map_err(storage)
    }

    pub fn release_source(&self, domain: &str, digest: &str) -> Result<Vec<u8>> {
        let bytes = {
            require(self.registered(domain, digest)?, "历史包身份不符")?;
            registered_archive(&*self.registry_connection()?, &self.root, digest)?
        };
        let package = Package::read(&bytes, Some(&self.root))?;
        require(
            package.digest == digest && package.manifest.id == domain,
            "历史包身份不符",
        )?;
        Ok(bytes)
    }

    /// Package upgrades are unrestricted as long as the domain identity matches;
    /// concept integer versions are validated in `Package::read`.
    pub fn check_release_successor(&self, domain: &str, _prior: &str, bytes: &[u8]) -> Result<()> {
        let next = Package::read(bytes, Some(&self.root))?;
        require(next.manifest.id == domain, "升级目标领域标识不匹配")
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
