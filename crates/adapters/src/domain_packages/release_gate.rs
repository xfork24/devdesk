//! Package switch helpers. Concept integer versions govern dependency
//! integrity; durable release-gate fencing is disabled.
use super::*;

impl DomainPackages {
    pub fn is_release_pilot(&self, _domain: &str, _release: &str, _project: &str) -> Result<bool> {
        Ok(false)
    }

    pub fn release_gate(&self, _domain: &str, _release: &str, _pilot: Option<&str>) -> Result<()> {
        Ok(())
    }

    pub fn finish_release(&self, _domain: &str, _release: &str) -> Result<()> {
        Ok(())
    }

    pub fn suspend_release(&self, _domain: &str, _release: &str) -> Result<()> {
        Ok(())
    }

    pub fn require_admission(
        &self,
        _domain: &str,
        _pilot: Option<&str>,
        _release: Option<&str>,
    ) -> Result<()> {
        Ok(())
    }

    pub fn require_project_admission(&self, _project: &str, _allow_pilot: bool) -> Result<()> {
        Ok(())
    }

    pub fn release_source(&self, domain: &str, digest: &str) -> Result<Vec<u8>> {
        let bytes = {
            let db = self.registry_connection()?;
            registered_archive(&db, &self.root, digest)?
        };
        let package = Package::read(&bytes, Some(&self.root))?;
        require(package.manifest.id == domain, "历史包身份不符")?;
        Ok(bytes)
    }

    /// Package upgrades are unrestricted as long as the domain identity matches;
    /// concept integer versions are validated in `Package::read`.
    pub fn check_release_successor(&self, domain: &str, _prior: &str, bytes: &[u8]) -> Result<()> {
        let next = Package::read(bytes, Some(&self.root))?;
        require(next.manifest.id == domain, "升级目标领域标识不匹配")
    }
}
