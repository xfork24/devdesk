use super::*;
use crate::domain_packages::DomainPackages;
use devdesk_core::extension_spi::{replace_platform_extension, unregister_platform_extension};
use rusqlite::{OptionalExtension, params};

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS external_extensions (
        id TEXT PRIMARY KEY, version INTEGER NOT NULL,
        dir_path TEXT NOT NULL, executable_rel TEXT NOT NULL,
        executable_sha256 TEXT NOT NULL, manifest_json TEXT NOT NULL,
        signature_status TEXT NOT NULL, review_digest TEXT NOT NULL, review_json TEXT NOT NULL,
        require_trusted INTEGER NOT NULL, sandbox_profile TEXT NOT NULL, enabled INTEGER NOT NULL,
        registered_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, degraded_reason TEXT
    );";

struct Registration {
    owner: Option<PathBuf>,
    review: Value,
    instance: Arc<ExternalProcessExtension>,
}

static REGISTRY: LazyLock<Mutex<BTreeMap<String, Registration>>> =
    LazyLock::new(|| Mutex::new(BTreeMap::new()));

pub(super) fn activate(
    owner: Option<&Path>,
    verified: VerifiedBundle,
    instance: Arc<ExternalProcessExtension>,
    persist: impl FnOnce(&VerifiedBundle) -> Result<()>,
) -> Result<Value> {
    let owner = owner.map(Path::canonicalize).transpose().map_err(storage)?;
    let id = &verified.manifest.id;
    let mut registry = REGISTRY.lock().unwrap_or_else(|error| error.into_inner());
    let current = registry.get(id);
    if let Some(current) = current {
        if current.owner != owner {
            return Err(err("conflict", format!("外部扩展 {id} 已由其他注册表管理")));
        }
        let previous_version = current.instance.descriptor.version;
        require(
            verified.manifest.version >= previous_version,
            "外部扩展版本不能降级",
        )?;
        if verified.manifest.version == previous_version {
            require(
                current.review["signature"]["payload_digest"]
                    == verified.review["signature"]["payload_digest"],
                "相同扩展版本的发布内容已变更",
            )?;
            if current.review["review_digest"] == verified.review_digest
                && current.instance.exec_path == instance.exec_path
            {
                persist(&verified)?;
                return Ok(current.review.clone());
            }
        }
    } else {
        require(
            registry.len() < MAX_EXTERNAL_EXTENSIONS,
            "动态外部扩展数量已达上限",
        )?;
    }
    let previous = current.map(|entry| entry.instance.clone() as Arc<dyn PlatformExtension>);
    replace_platform_extension(previous.as_ref(), instance.clone(), || persist(&verified))?;
    registry.insert(
        id.clone(),
        Registration {
            owner,
            review: verified.review.clone(),
            instance,
        },
    );
    Ok(verified.review)
}

pub(super) fn deactivate(
    owner: &Path,
    id: &str,
    persist: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let owner = owner.canonicalize().map_err(storage)?;
    let mut registry = REGISTRY.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(registration) = registry.get(id)
        && registration.owner.as_deref() == Some(&owner)
    {
        let instance: Arc<dyn PlatformExtension> = registration.instance.clone();
        unregister_platform_extension(&instance, persist)?;
        registry.remove(id);
        return Ok(());
    }
    persist()
}

pub fn register_external_extension(
    dir: &Path,
    trusted_keys: &[TrustedKey],
    approved_review_digest: Option<&str>,
    require_trusted_signature: bool,
) -> Result<Value> {
    let verified = verify_bundle(dir, trusted_keys)?;
    authorize_bundle(&verified, approved_review_digest, require_trusted_signature)?;
    let instance = build_instance(&verified)?;
    activate(None, verified, instance, |_| Ok(()))
}

pub fn list_external_extensions() -> Value {
    let registry = REGISTRY.lock().unwrap_or_else(|error| error.into_inner());
    let extensions: Vec<_> = registry
        .iter()
        .map(|(id, entry)| {
            json!({
                "id": id,"version":entry.instance.descriptor.version,"review":entry.review,
            })
        })
        .collect();
    json!({"extensions":extensions})
}

pub fn shutdown_external_extensions() {
    let mut registry = REGISTRY.lock().unwrap_or_else(|error| error.into_inner());
    for (_, entry) in std::mem::take(&mut *registry) {
        let instance: Arc<dyn PlatformExtension> = entry.instance.clone();
        let _ = unregister_platform_extension(&instance, || Ok(()));
        entry.instance.shutdown();
    }
}

type StoredExtension = (String, u32, String, String, String, bool);

fn stored_extensions(db: &Connection) -> Result<Vec<StoredExtension>> {
    let mut query = db
        .prepare(
            "SELECT id,version,dir_path,executable_sha256,review_digest,require_trusted
         FROM external_extensions WHERE enabled=1 ORDER BY id",
        )
        .map_err(storage)?;
    query
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(storage)
}

pub(crate) fn restore(db: &Connection, owner: &Path, trusted: &[TrustedKey]) -> Result<()> {
    for (id, version, dir, sha, digest, require_trusted) in stored_extensions(db)? {
        let result = (|| {
            let verified = verify_bundle(Path::new(&dir), trusted)?;
            require(
                verified.manifest.id == id
                    && verified.manifest.version == version
                    && verified.manifest.executable_sha256 == sha,
                "外部扩展内容与已保存条目不符",
            )?;
            authorize_bundle(&verified, Some(&digest), require_trusted)?;
            let instance = build_instance(&verified)?;
            activate(Some(owner), verified, instance, |_| {
                db.execute(
                    "UPDATE external_extensions SET degraded_reason=NULL WHERE id=?1",
                    [&id],
                )
                .map_err(storage)?;
                Ok(())
            })
        })();
        if let Err(error) = result {
            deactivate(owner, &id, || mark_degraded(db, &id, &error.code))?;
        }
    }
    Ok(())
}

pub(crate) fn package_dependency_unavailable(db: &Connection, digest: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM domain_package_metadata m, json_each(m.required_extensions) requirement
            JOIN external_extensions e ON substr(requirement.value, 1, instr(requirement.value, '/') - 1)=e.id
            WHERE m.digest=?1 AND (e.enabled=0 OR e.degraded_reason IS NOT NULL
                OR (requirement.value != (e.id || '/' || e.version)
                    AND NOT EXISTS (
                        SELECT 1 FROM json_each(COALESCE(json_extract(e.manifest_json,'$.satisfies'),'[]')) s
                        WHERE requirement.value = (e.id || '/' || s.value))))
        )",
        [digest],
        |row| row.get(0),
    ).map_err(storage)
}

fn mark_degraded(db: &Connection, id: &str, reason: &str) -> Result<()> {
    db.execute(
        "UPDATE external_extensions SET degraded_reason=?1 WHERE id=?2",
        params![reason, id],
    )
    .map_err(storage)?;
    Ok(())
}

pub(crate) fn revalidate_trust(
    db: &Connection,
    owner: &Path,
    trusted: &[TrustedKey],
) -> Result<()> {
    let mut query = db
        .prepare(
            "SELECT id,review_json,require_trusted FROM external_extensions
         WHERE enabled=1 AND degraded_reason IS NULL ORDER BY id",
        )
        .map_err(storage)?;
    let rows = query
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
            ))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    for (id, review, require_trusted) in rows {
        let review: Value = serde_json::from_str(&review).map_err(storage)?;
        let signature = &review["signature"];
        let key = signature["public_key"].as_str().and_then(|public_key| {
            trusted
                .iter()
                .find(|key| key.public_key.trim() == public_key.trim())
        });
        let observed = match (signature["status"].as_str(), key) {
            (Some("unsigned"), _) | (Some("self_signed"), None) => continue,
            (_, Some(key))
                if signature["status"] == "trusted"
                    && signature["key_id"] == key.key_id
                    && signature["publisher"] == key.publisher =>
            {
                continue;
            }
            (_, None) if require_trusted => "extension_signature_untrusted",
            _ => "extension_review_mismatch",
        };
        deactivate(owner, &id, || mark_degraded(db, &id, observed))?;
    }
    Ok(())
}

impl DomainPackages {
    pub fn enable_external_extension(
        &self,
        dir: &Path,
        approved: &str,
        require_trusted: bool,
        upgrade: bool,
    ) -> Result<Value> {
        reject_symlink(dir)?;
        let dir = dir.canonicalize().map_err(storage)?;
        let trusted = self.trusted_keys()?;
        let verified = verify_bundle(&dir, &trusted)?;
        authorize_bundle(&verified, Some(approved), require_trusted)?;
        let instance = build_instance(&verified)?;
        let mut db = self.db.lock().unwrap();
        let tx = db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(storage)?;
        require(
            Self::trusted_keys_locked(&tx)? == trusted,
            "外部扩展握手期间信任列表发生变化，请重新审阅",
        )?;
        let previous: Option<(u32, bool, String)> = tx
            .query_row(
                "SELECT version,enabled,review_json FROM external_extensions WHERE id=?1",
                [&verified.manifest.id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(storage)?;
        match previous {
            Some((version, true, _)) if upgrade => {
                require(verified.manifest.version > version, "升级需要较高的新版本")?;
            }
            Some((version, true, review)) => {
                let review: Value = serde_json::from_str(&review).map_err(storage)?;
                require(
                    verified.manifest.version == version,
                    "请使用扩展升级接口切换版本",
                )?;
                require(
                    verified.review["signature"]["payload_digest"]
                        == review["signature"]["payload_digest"],
                    "相同扩展版本的发布内容已变更",
                )?;
            }
            _ => require(!upgrade, "待升级扩展未注册")?,
        }
        let dir = dir
            .to_str()
            .ok_or_else(|| err("invalid_params", "外部扩展目录需要 UTF-8 路径"))?;
        let review = activate(Some(&self.root), verified, instance, |bundle| {
            let manifest = &bundle.manifest;
            let profile = if manifest.sandbox_profile == SandboxProfile::Restricted {
                "restricted"
            } else {
                "unsandboxed"
            };
            tx.execute(
                "INSERT INTO external_extensions(id,version,dir_path,executable_rel,executable_sha256,
                    manifest_json,signature_status,review_digest,review_json,require_trusted,
                    sandbox_profile,enabled,registered_at,updated_at)
                VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,1,unixepoch(),unixepoch())
                ON CONFLICT(id) DO UPDATE SET version=excluded.version,dir_path=excluded.dir_path,
                    executable_rel=excluded.executable_rel,executable_sha256=excluded.executable_sha256,
                    manifest_json=excluded.manifest_json,signature_status=excluded.signature_status,
                    review_digest=excluded.review_digest,review_json=excluded.review_json,
                    require_trusted=excluded.require_trusted,sandbox_profile=excluded.sandbox_profile,
                    enabled=1,updated_at=excluded.updated_at,degraded_reason=NULL",
                params![manifest.id,manifest.version,dir,manifest.executable,manifest.executable_sha256,
                    serde_json::to_string(manifest).map_err(storage)?,bundle.sig_status,bundle.review_digest,
                    bundle.review.to_string(),require_trusted,profile],
            ).map_err(storage)?;
            tx.commit().map_err(storage)
        })?;
        // An operator who registers a bundled extension by hand has chosen to run it.
        builtin::clear_disabled(&db, review["extension"]["id"].as_str().unwrap_or_default())?;
        Ok(review)
    }

    pub fn disable_external_extension(&self, id: &str) -> Result<Value> {
        let db = self.db.lock().unwrap();
        if builtin::disable(&db, &self.root, id)? {
            return Ok(json!({"id":id,"unregistered":true,"builtin":true}));
        }
        let mut changed = 0;
        deactivate(&self.root, id, || {
            changed = db.execute(
                "UPDATE external_extensions SET enabled=0,updated_at=unixepoch(),degraded_reason=NULL
                 WHERE id=?1 AND enabled=1",
                [id],
            ).map_err(storage)?;
            Ok(())
        })?;
        Ok(json!({"id":id,"unregistered":changed > 0}))
    }

    pub fn external_extensions(&self) -> Result<Value> {
        let db = self.db.lock().unwrap();
        let mut query = db.prepare(
            "SELECT id,version,review_json,enabled,degraded_reason FROM external_extensions ORDER BY id",
        ).map_err(storage)?;
        let entries = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u32>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, bool>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(storage)?;
        let mut extensions = Vec::new();
        for entry in entries {
            let (id, version, review, enabled, degraded_reason) = entry.map_err(storage)?;
            let status = match (enabled, degraded_reason.is_some()) {
                (false, _) => "disabled",
                (true, true) => "degraded",
                (true, false) => "active",
            };
            extensions.push(json!({"id":id,"version":version,"status":status,
                "degraded_reason":degraded_reason,"review":serde_json::from_str::<Value>(&review).map_err(storage)?}));
        }
        extensions.extend(builtin::list(&db)?);
        Ok(json!({"extensions":extensions}))
    }
}
