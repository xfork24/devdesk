//! The review of a package archive, computed once per archive digest and trust
//! store. Every gate still compares it with the candidate; only unpacking and
//! validating the same bytes again is saved.
use super::*;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

type Reviews = HashMap<String, (String, Value)>;
static REVIEWS: LazyLock<Mutex<Reviews>> = LazyLock::new(Mutex::default);

/// Everything a review reads besides the archive: the installation, its trusted
/// keys and the operator's release policy.
fn trust_version(workspace: &Workspace) -> Result<String> {
    let keys = workspace.domain_packages()?.trusted_keys()?;
    let root = workspace.global.root();
    let policy = fs::read(std::path::Path::new(&root).join("domain-release-trust.json"))
        .map_or_else(|_| String::new(), |bytes| MaterialRef::digest(&bytes));
    Ok(configuration_hash(&(root, keys, policy)))
}

/// `bytes` is asked for only when this archive was not reviewed under the
/// current trust store.
pub(super) fn review(
    workspace: &Workspace,
    digest: &str,
    bytes: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<Value> {
    let version = trust_version(workspace)?;
    let locked = || REVIEWS.lock().map_err(|_| storage("包审查缓存不可用"));
    if let Some((known, review)) = locked()?.get(digest)
        && *known == version
    {
        return Ok(review.clone());
    }
    let bytes = bytes()?;
    require(
        MaterialRef::digest(&bytes) == digest,
        "待审查归档的摘要不符",
    )?;
    let review = workspace.domain_packages()?.review(&bytes)?;
    // Only the current trust store matters, so an entry is replaced, not added.
    locked()?.insert(digest.to_owned(), (version, review.clone()));
    Ok(review)
}
