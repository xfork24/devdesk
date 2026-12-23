//! Operator-provisioned publisher keys for specific domain IDs.
use super::package::Package;
use super::signature::{TrustedKey, decode_public_key};
use super::*;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReleaseTrust {
    domains: BTreeMap<String, Vec<TrustedKey>>,
}

impl ReleaseTrust {
    pub(super) fn load(root: &Path) -> Result<Self> {
        let path = root.join("domain-release-trust.json");
        reject_symlink(&path)?;
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(storage(error)),
        };
        let policy: Self = serde_json::from_slice(&bytes).map_err(|_| {
            err(
                "domain_release_policy",
                "无法读取 domain-release-trust.json；请核对发布信任策略",
            )
        })?;
        for (domain, keys) in &policy.domains {
            require(is_identifier(domain), "发布信任策略中的领域 ID 无效")?;
            let mut ids = BTreeSet::new();
            let mut public_keys = BTreeSet::new();
            for key in keys {
                require(
                    is_identifier(&key.key_id)
                        && !key.publisher.trim().is_empty()
                        && ids.insert(&key.key_id)
                        && public_keys.insert(decode_public_key(&key.public_key)?),
                    "发布信任策略的发布者无效，或重复登记密钥",
                )?;
            }
        }
        Ok(policy)
    }

    pub(super) fn keys<'a>(&'a self, domain: &str, local: &'a [TrustedKey]) -> &'a [TrustedKey] {
        self.domains.get(domain).map_or(local, Vec::as_slice)
    }

    /// Whether the policy of any domain accepts packages signed with this key.
    pub(super) fn names(&self, public_key: &str) -> bool {
        self.domains
            .values()
            .flatten()
            .any(|key| key.public_key.trim() == public_key)
    }

    pub(super) fn enforce(&self, package: &Package) -> Result<()> {
        if let Some(keys) = self.domains.get(&package.manifest.id) {
            Self::require_trusted(&package.signature_report(keys).status)?;
        }
        Ok(())
    }

    pub(super) fn require_trusted(status: &str) -> Result<()> {
        match status {
            "trusted" => Ok(()),
            "unsigned" => Err(err(
                "domain_signature_required",
                "当前策略要求领域包必须携带受信任的 Ed25519 签名",
            )),
            _ => Err(err(
                "domain_signature_untrusted",
                "领域包公钥未获该领域的发布信任，请核对轮换或撤销记录",
            )),
        }
    }
}
