//! No-op release trust policy: packages are trusted by integer concept version only.
use super::package::Package;
use super::signature::TrustedKey;
use super::*;

#[derive(Default)]
pub(super) struct ReleaseTrust;

impl ReleaseTrust {
    pub(super) fn load(_root: &Path) -> Result<Self> {
        Ok(Self)
    }

    pub(super) fn keys<'a>(&'a self, _domain: &str, local: &'a [TrustedKey]) -> &'a [TrustedKey] {
        local
    }

    pub(super) fn enforce(&self, _package: &Package) -> Result<()> {
        Ok(())
    }

    pub(super) fn require_trusted(_status: &str) -> Result<()> {
        Ok(())
    }
}
