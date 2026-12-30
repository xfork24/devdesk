use super::*;

fn allow_package_rebuilds(db: &Connection) -> Result<()> {
    let schema: String = db
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type='table' AND name='domain_packages'",
            [],
            |row| row.get(0),
        )
        .map_err(storage)?;
    if !schema
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
        .contains("unique(id,version)")
    {
        return Ok(());
    }
    db.execute_batch("PRAGMA foreign_keys=OFF;")
        .map_err(storage)?;
    let result = db.execute_batch(
        "BEGIN IMMEDIATE;
         CREATE TABLE domain_packages_rebuilt(
            digest TEXT PRIMARY KEY, id TEXT NOT NULL, version TEXT NOT NULL, zip BLOB NOT NULL);
         INSERT INTO domain_packages_rebuilt SELECT digest,id,version,zip FROM domain_packages;
         DROP TABLE domain_packages;
         ALTER TABLE domain_packages_rebuilt RENAME TO domain_packages;
         COMMIT;",
    );
    if result.is_err() {
        let _ = db.execute_batch("ROLLBACK;");
    }
    db.execute_batch("PRAGMA foreign_keys=ON;")
        .map_err(storage)?;
    result.map_err(storage)
}

/// A managed installation retains permission to read exactly one immutable
/// release archive. It does not retain a workbench login or project access.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ArchiveLocation {
    Registry { delivery: FileDelivery },
    Material { delivery: FileDelivery },
    LegacyMaterial { source: MaterialRef },
}

impl ArchiveLocation {
    fn source(&self) -> &MaterialRef {
        match self {
            Self::Material { delivery } | Self::Registry { delivery } => &delivery.source,
            Self::LegacyMaterial { source } => source,
        }
    }

    fn read(&self, root: &Path, expected: &str) -> Result<Vec<u8>> {
        let pin = self.source();
        require(
            pin.sha256 == expected
                && pin.media_type == "application/zip"
                && matches!(pin.purpose.as_str(), "domain-package" | "package"),
            "安装归档与原件不符",
        )?;
        if let Self::Material { delivery } = self {
            delivery.validate(pin)?;
            require(
                delivery.owner.role == FileCustodian::Builder
                    && project_domain_id(root, &pin.project_id)?
                        .as_deref()
                        .unwrap_or("core")
                        == delivery.owner.domain_id,
                "安装归档保管方不符",
            )?;
        } else {
            require(
                matches!(self, Self::LegacyMaterial { .. }),
                "安装归档已丢失",
            )?;
        }
        let directory = SqliteStore::project_path(root, &pin.project_id)?;
        let mut artifact = ArtifactSeal::binary(
            pin.material_id.clone(),
            &material_owner(Some(&pin.project_id))?,
            &pin.media_type,
            &[],
            Origin::External,
        )?
        .artifact;
        artifact.sha256 = expected.to_owned();
        let bytes = FileArtifacts::new(directory).read_binary(&artifact)?;
        pin.verify(&bytes)?;
        Ok(bytes)
    }
}

/// The empty BLOB is an explicit discriminator for a managed release. Older
/// registry schemas and independently installed packages retain inline ZIPs.
pub(crate) fn registered_archive(db: &Connection, root: &Path, expected: &str) -> Result<Vec<u8>> {
    let (package, bytes): (String, Vec<u8>) = db
        .query_row(
            "SELECT id,zip FROM domain_packages WHERE digest=?",
            [expected],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(storage)?
        .ok_or_else(|| err("not_found", "领域包尚未安装"))?;
    let indexed: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema
                       WHERE type='table' AND name='domain_package_archives')",
            [],
            |r| r.get(0),
        )
        .map_err(storage)?;
    let raw: Option<String> = if indexed {
        db.query_row(
            "SELECT location FROM domain_package_archives WHERE digest=?",
            [expected],
            |r| r.get(0),
        )
        .optional()
        .map_err(storage)?
    } else {
        None
    };
    let location = raw
        .as_deref()
        .map(serde_json::from_str::<ArchiveLocation>)
        .transpose()
        .map_err(storage)?;
    match location {
        Some(ArchiveLocation::Registry { delivery }) => {
            delivery.validate(&delivery.source)?;
            delivery.source.verify(&bytes)?;
            require(
                delivery.owner.domain_id == package
                    && delivery.owner.role == FileCustodian::Installer
                    && delivery.source.purpose == "installation"
                    && delivery.source.project_id == "installation"
                    && delivery.source.material_id == expected
                    && delivery.sha256 == expected,
                "安装原件归属与交付记录不符",
            )?;
            Ok(bytes)
        }
        Some(location) => {
            require(bytes.is_empty(), "已登记原件的安装不能再存档正文")?;
            location.read(root, expected)
        }
        None => {
            require(!bytes.is_empty(), "安装归档内容为空")?;
            Ok(bytes)
        }
    }
}

impl DomainPackages {
    pub fn registry_exists(root: &Path) -> bool {
        root.join("domain-packages.sqlite3").exists()
    }

    pub fn open(root: &Path, data_parent: &Path) -> Result<Self> {
        let bundled = crate::external_extensions::builtin::default_source();
        Self::open_with_bundled(
            root,
            data_parent,
            bundled
                .as_ref()
                .map(|(dir, keys)| (dir.as_path(), keys.as_slice())),
        )
    }

    /// Opens the registry and enables the extensions bundled with the Host: `bundled` is their
    /// directory and the release keys that may vouch for them.
    pub fn open_with_bundled(
        root: &Path,
        data_parent: &Path,
        bundled: Option<(&Path, &[signature::TrustedKey])>,
    ) -> Result<Self> {
        let release_trust = release_trust::ReleaseTrust::load(root)?;
        let path = root.join("domain-packages.sqlite3");
        reject_symlink(&path)?;
        let db = Connection::open(path).map_err(storage)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS domain_packages(
                digest TEXT PRIMARY KEY, id TEXT NOT NULL, version TEXT NOT NULL,
                zip BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS domain_package_history(
                seq INTEGER PRIMARY KEY, digest TEXT NOT NULL, action TEXT NOT NULL,
                receipt TEXT NOT NULL, recorded_at INTEGER NOT NULL DEFAULT(unixepoch()));
             CREATE INDEX IF NOT EXISTS domain_package_history_digest ON domain_package_history(digest,action,seq);
             CREATE TABLE IF NOT EXISTS domain_package_archives(
                digest TEXT PRIMARY KEY REFERENCES domain_packages(digest) ON DELETE CASCADE,
                location TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS domain_package_metadata(
                digest TEXT PRIMARY KEY REFERENCES domain_packages(digest) ON DELETE CASCADE,
                id TEXT NOT NULL,
                version TEXT NOT NULL,
                required_extensions TEXT NOT NULL,
                summary TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS domain_package_identities(
                digest TEXT PRIMARY KEY, id TEXT NOT NULL);
             INSERT OR IGNORE INTO domain_package_identities SELECT digest,id FROM domain_packages;
             CREATE TABLE IF NOT EXISTS domain_projects(
                project TEXT PRIMARY KEY, digest TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS domain_release_gate(
                domain TEXT PRIMARY KEY, release TEXT NOT NULL, pilot TEXT);
             CREATE INDEX IF NOT EXISTS domain_projects_digest ON domain_projects(digest);
             CREATE TABLE IF NOT EXISTS enabled_domains(
                domain_id TEXT PRIMARY KEY,
                digest TEXT NOT NULL REFERENCES domain_packages(digest),
                epoch INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS unloaded_domains(domain_id TEXT PRIMARY KEY);
             CREATE TABLE IF NOT EXISTS domain_epoch_clock(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                epoch INTEGER NOT NULL,
                primary_domain TEXT);
             CREATE TABLE IF NOT EXISTS domain_trusted_keys(
                key_id TEXT PRIMARY KEY,
                publisher TEXT NOT NULL,
                public_key TEXT NOT NULL,
                added_at INTEGER NOT NULL);
             INSERT OR IGNORE INTO domain_epoch_clock VALUES(1, 0, NULL);",
        )
        .map_err(storage)?;
        allow_package_rebuilds(&db)?;
        db.execute_batch(storage::SCHEMA).map_err(storage)?;
        storage::restore_package_identities(&db)?;
        db.execute_batch(crate::external_extensions::EXTERNAL_EXTENSION_SCHEMA)
            .map_err(storage)?;
        db.execute_batch(crate::external_extensions::builtin::SCHEMA)
            .map_err(storage)?;
        crate::external_extensions::registry::restore(&db, root, &Self::trusted_keys_locked(&db)?)?;
        if let Some((dir, keys)) = bundled {
            crate::external_extensions::builtin::enable_bundled(&db, root, dir, keys);
        }
        // Backfill old metadata rows once so the package list reads only the index.
        let unindexed: Vec<String> = {
            let mut query = db
                .prepare(
                    "SELECT p.digest FROM domain_packages p
                     LEFT JOIN domain_package_metadata m ON m.digest=p.digest
                     WHERE json_type(m.summary,'$.runtime') IS NULL",
                )
                .map_err(storage)?;
            query
                .query_map([], |row| row.get(0))
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?
        };
        for installed_digest in unindexed {
            if let Ok(archive) = registered_archive(&db, root, &installed_digest)
                && let Ok(package) = Package::read(&archive, Some(root))
                && package.digest == installed_digest
            {
                insert_package_metadata(&db, &package)?;
            }
        }
        let (mut clock_epoch, mut primary_domain): (u64, Option<String>) = db
            .query_row(
                "SELECT epoch, primary_domain FROM domain_epoch_clock WHERE singleton=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(storage)?;
        let rows: Vec<(String, String, u64)> = {
            let mut query = db
                .prepare(
                    "SELECT e.domain_id, e.digest, e.epoch
                     FROM enabled_domains e
                     JOIN domain_packages p ON p.digest=e.digest
                     ORDER BY e.domain_id",
                )
                .map_err(storage)?;
            query
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                .map_err(storage)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(storage)?
        };
        let mut slots = BTreeMap::new();
        let mut fallback_occurred = false;
        for (domain_id, installed_digest, domain_epoch) in rows {
            clock_epoch = clock_epoch.max(domain_epoch);
            match storage::require_configured_storage(&db, &domain_id) {
                Ok(()) => {
                    let archive = registered_archive(&db, root, &installed_digest)?;
                    if crate::external_extensions::registry::package_dependency_unavailable(
                        &db,
                        &installed_digest,
                    )? {
                        fallback_occurred = true;
                        clock_epoch = next_epoch(clock_epoch)?;
                        eprintln!(
                            "{}",
                            json!({"type":"domain_startup_fallback","domain":domain_id,
                            "epoch":clock_epoch,"reason":"extension_unavailable"})
                        );
                        continue;
                    }
                    let package = Arc::new(Package::read(&archive, Some(root))?);
                    if package.manifest.id != domain_id {
                        return Err(err("storage", "活动领域包标识与存储内容不符"));
                    }
                    if let Err(error) = release_trust.enforce(&package) {
                        fallback_occurred = true;
                        clock_epoch = next_epoch(clock_epoch)?;
                        db.execute(
                            "DELETE FROM enabled_domains WHERE domain_id=?",
                            [&domain_id],
                        )
                        .map_err(storage)?;
                        eprintln!(
                            "{}",
                            json!({"type":"domain_startup_fallback","domain":domain_id,
                            "epoch":clock_epoch,"reason":error.code})
                        );
                        continue;
                    }
                    if let Err(error) =
                        storage::recover_configured_projects(&db, root, data_parent, &domain_id)
                    {
                        eprintln!(
                            "{}",
                            json!({"type":"domain_project_recovery_failed","domain":domain_id,
                                "reason":error.code,"message":error.message})
                        );
                    }
                    slots.insert(
                        domain_id.clone(),
                        Arc::new(DomainSlot::new(
                            domain_id,
                            Some(EnabledDomain {
                                epoch: domain_epoch,
                                package,
                            }),
                        )),
                    );
                }
                Err(error) if error.code == DOMAIN_STORAGE_UNAVAILABLE => {
                    fallback_occurred = true;
                    clock_epoch = next_epoch(clock_epoch)?;
                    db.execute(
                        "DELETE FROM enabled_domains WHERE domain_id=?",
                        [&domain_id],
                    )
                    .map_err(storage)?;
                    eprintln!(
                        "{}",
                        json!({"type":"domain_startup_fallback","domain":domain_id,
                            "epoch":clock_epoch,"reason":error.code,"message":error.message})
                    );
                }
                Err(error) => return Err(error),
            }
        }
        if primary_domain
            .as_deref()
            .is_none_or(|id| !slots.contains_key(id))
        {
            primary_domain = slots.keys().next().cloned();
            fallback_occurred = true;
        }
        if fallback_occurred {
            db.execute(
                "UPDATE domain_epoch_clock SET epoch=?1, primary_domain=?2 WHERE singleton=1",
                params![clock_epoch, primary_domain],
            )
            .map_err(storage)?;
        }
        Ok(Self {
            root: root.into(),
            data_parent: data_parent.into(),
            release_trust,
            db: Mutex::new(db),
            clock: RwLock::new(ClockState {
                epoch: clock_epoch,
                primary_domain,
            }),
            slots: RwLock::new(slots),
            builtin: RwLock::default(),
            earlier: Mutex::default(),
        })
    }
    pub fn installed(&self) -> Result<Value> {
        let db = self.registry_connection()?;
        let mut query = db
            .prepare(
                "SELECT p.digest,p.id,p.version,json_extract(m.summary,'$.runtime'),
                 (SELECT receipt FROM domain_package_history WHERE digest=p.digest AND action='install' ORDER BY seq DESC LIMIT 1),
                 (SELECT receipt FROM domain_package_history WHERE digest=p.digest AND action='activate' ORDER BY seq DESC LIMIT 1)
                 FROM domain_packages p LEFT JOIN domain_package_metadata m ON m.digest=p.digest
                 ORDER BY p.id,p.version,p.digest",
            )
            .map_err(storage)?;
        let rows = query
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)?;
        Ok(json!(
            rows.into_iter()
                .map(|(digest, id, version, runtime, install, activation)| {
                    let mut item = json!({"digest":digest,"id":id,"version":version});
                    if let Some(runtime) = runtime {
                        item["runtime"] = json!(runtime);
                    }
                    for (key, raw) in [("installation", install), ("activation", activation)] {
                        if let Some(encoded) = raw {
                            item[key] = serde_json::from_str(&encoded).map_err(storage)?;
                        }
                    }
                    Ok(item)
                })
                .collect::<Result<Vec<_>>>()?
        ))
    }

    pub(crate) fn trusted_keys_locked(db: &Connection) -> Result<Vec<signature::TrustedKey>> {
        let mut query = db
            .prepare(
                "SELECT key_id, publisher, public_key, added_at
                 FROM domain_trusted_keys ORDER BY key_id",
            )
            .map_err(storage)?;
        query
            .query_map([], |row| {
                Ok(signature::TrustedKey {
                    key_id: row.get(0)?,
                    publisher: row.get(1)?,
                    public_key: row.get(2)?,
                    added_at: row.get(3)?,
                })
            })
            .map_err(storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage)
    }

    pub fn add_trusted_key(
        &self,
        key_id: &str,
        publisher: &str,
        public_key: &str,
    ) -> Result<Value> {
        require(
            !key_id.trim().is_empty() && key_id.len() <= 128 && is_identifier(key_id),
            "信任公钥 key_id 需要合法标识",
        )?;
        require(
            !publisher.trim().is_empty() && publisher.len() <= 160,
            "发布者名称不能为空且不超过 160 字符",
        )?;
        signature::decode_public_key(public_key)?;
        let added_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let db = self.registry_connection()?;
        db.execute(
            "INSERT INTO domain_trusted_keys(key_id, publisher, public_key, added_at)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(key_id) DO UPDATE SET
                publisher=excluded.publisher,
                public_key=excluded.public_key,
                added_at=excluded.added_at",
            params![key_id, publisher.trim(), public_key.trim(), added_at],
        )
        .map_err(storage)?;
        crate::external_extensions::registry::revalidate_trust(
            &db,
            &self.root,
            &Self::trusted_keys_locked(&db)?,
        )?;
        Ok(json!({
            "key_id": key_id,
            "publisher": publisher.trim(),
            "public_key": public_key.trim(),
            "added_at": added_at,
        }))
    }

    pub fn list_trusted_keys(&self) -> Result<Value> {
        let db = self.registry_connection()?;
        let keys = Self::trusted_keys_locked(&db)?;
        Ok(json!({ "keys": keys }))
    }

    pub fn trusted_keys(&self) -> Result<Vec<signature::TrustedKey>> {
        let db = self.registry_connection()?;
        Self::trusted_keys_locked(&db)
    }

    /// Whether packages signed with this key can count as trusted here.
    pub fn trusts_publisher(&self, public_key: &str) -> Result<bool> {
        Ok(self
            .trusted_keys()?
            .iter()
            .any(|key| key.public_key.trim() == public_key)
            || release_trust::ReleaseTrust::load(&self.root)?.names(public_key))
    }

    pub fn remove_trusted_key(&self, key_id: &str) -> Result<Value> {
        let db = self.registry_connection()?;
        let removed = db
            .execute("DELETE FROM domain_trusted_keys WHERE key_id=?", [key_id])
            .map_err(storage)?;
        if removed > 0 {
            crate::external_extensions::registry::revalidate_trust(
                &db,
                &self.root,
                &Self::trusted_keys_locked(&db)?,
            )?;
        }
        Ok(json!({ "key_id": key_id, "removed": removed > 0 }))
    }

    /// Pre-install read-only signature & permission manifest review (does not mutate state).
    pub fn review(&self, bytes: &[u8]) -> Result<Value> {
        let package = Package::read(bytes, None)?;
        let db = self.registry_connection()?;
        let trusted = Self::trusted_keys_locked(&db)?;
        Ok(package.permission_review(self.release_trust.keys(&package.manifest.id, &trusted)))
    }

    pub fn install(&self, bytes: &[u8]) -> Result<Value> {
        let require_signed = std::env::var("DEVDESK_REQUIRE_SIGNED_DOMAINS")
            .ok()
            .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes"));
        self.install_with_options(bytes, None, require_signed)
    }

    pub fn install_with_options(
        &self,
        bytes: &[u8],
        approved_review_digest: Option<&str>,
        require_trusted_signature: bool,
    ) -> Result<Value> {
        self.install_archive(
            bytes,
            approved_review_digest,
            require_trusted_signature,
            None,
        )
    }

    /// Only a signed candidate on the managed release path may bind a source
    /// material. Legacy candidates keep their exact historical project pin.
    pub fn install_material(
        &self,
        engine: &Engine,
        pin: &MaterialRef,
        approved_review_digest: &str,
    ) -> Result<Value> {
        let bytes = engine.read_material(pin)?;
        let location = if let Some(delivery) = engine.material_delivery(pin)? {
            delivery.validate(pin)?;
            ArchiveLocation::Material { delivery }
        } else {
            ArchiveLocation::LegacyMaterial {
                source: pin.clone(),
            }
        };
        self.install_archive(&bytes, Some(approved_review_digest), true, Some(location))
    }

    fn install_archive(
        &self,
        bytes: &[u8],
        approved_review_digest: Option<&str>,
        require_trusted_signature: bool,
        managed: Option<ArchiveLocation>,
    ) -> Result<Value> {
        let package = Package::read(bytes, None)?;
        for contract in &package.manifest.services {
            use devdesk_core::service_runtime::capability;
            if contract["internal"] != true && !capability::declaration(contract).is_null() {
                let inventory = capability::inventory(&package.manifest.services, contract)?;
                let row = json!({"service":contract["id"],"version":contract["version"],"contract":contract,"digest":package.digest});
                Self::preflight_service(&row, &inventory)?;
                let profile = Self::development_profile(&row)?;
                if let Some(keys) = profile.get("trusted_keys") {
                    let trust: Vec<signature::TrustedKey> = serde_json::from_value(keys.clone())
                        .map_err(|_| invalid("无效的发布者配置"))?;
                    if package.signature_report(&trust).status != "trusted" {
                        return Err(err("untrusted_release", "发布者未授权"));
                    }
                }
            }
        }
        let mut db = self.registry_connection()?;
        let trusted = Self::trusted_keys_locked(&db)?;
        let review =
            package.permission_review(self.release_trust.keys(&package.manifest.id, &trusted));
        self.release_trust.enforce(&package)?;
        if require_trusted_signature {
            release_trust::ReleaseTrust::require_trusted(
                review["signature"]["status"].as_str().unwrap_or("unsigned"),
            )?;
        }
        if let Some(expected) = approved_review_digest
            && review["review_digest"].as_str() != Some(expected)
        {
            return Err(err(
                "domain_review_mismatch",
                "领域包权限审阅摘要与已确认摘要不符，请重新审阅包内容和信任状态",
            ));
        }
        let mut evidence = package.summary();
        evidence["source"] = json!(if managed.is_some() {
            "managed_material"
        } else {
            "archive"
        });
        evidence["signature"] = review["signature"]["status"].clone();
        evidence["review_digest"] = review["review_digest"].clone();
        evidence["review_verified"] = json!(approved_review_digest.is_some());
        let (location, inline) = if let Some(location) = managed {
            (location, &[][..])
        } else {
            let pin = MaterialRef {
                project_id: "installation".into(),
                material_id: package.digest.clone(),
                name: format!("{}.zip", package.manifest.id),
                sha256: package.digest.clone(),
                revision: 1,
                size: bytes.len() as u64,
                media_type: "application/zip".into(),
                purpose: "installation".into(),
            };
            let delivery = FileDelivery::new(
                &pin,
                package.manifest.id.clone(),
                FileCustodian::Installer,
                false,
            )?;
            (ArchiveLocation::Registry { delivery }, bytes)
        };
        let tx = db.transaction().map_err(storage)?;
        let inserted = tx
            .execute(
                "INSERT INTO domain_packages VALUES(?,?,?,?) ON CONFLICT(digest) DO NOTHING",
                params![
                    package.digest,
                    package.manifest.id,
                    package.manifest.version,
                    inline
                ],
            )
            .map_err(storage)?;
        if inserted == 1 {
            tx.execute(
                "INSERT INTO domain_package_archives(digest,location) VALUES(?,?)",
                params![
                    package.digest,
                    serde_json::to_string(&location).map_err(storage)?
                ],
            )
            .map_err(storage)?;
        }
        insert_package_metadata(&tx, &package)?;
        // Project membership outlives the installed archive.
        tx.execute(
            "INSERT INTO domain_package_identities VALUES(?,?) ON CONFLICT(digest) DO UPDATE SET id=excluded.id",
            params![package.digest, package.manifest.id],
        )
        .map_err(storage)?;
        tx.execute(
            "INSERT INTO domain_package_history(digest,action,receipt) VALUES(?,'install',?)",
            params![package.digest, evidence.to_string()],
        )
        .map_err(storage)?;
        tx.commit().map_err(storage)?;
        let mut summary = package.summary();
        summary["installation"] = evidence;
        summary["signature"] = review["signature"].clone();
        summary["review_digest"] = review["review_digest"].clone();
        summary["review"] = review;
        Ok(summary)
    }
}
pub(super) fn insert_package_metadata(db: &Connection, package: &Package) -> Result<()> {
    let required_extensions =
        serde_json::to_string(&package.manifest.requires.extensions).map_err(storage)?;
    let runtime = package.runtime().map(|runtime| {
        if runtime.entry.ends_with(".wasm") {
            ".wasm"
        } else {
            ".mjs"
        }
    });
    let mut summary = package.summary();
    summary["runtime"] = json!(runtime);
    db.execute(
        "INSERT INTO domain_package_metadata(digest, id, version, required_extensions, summary)
         VALUES(?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(digest) DO UPDATE SET
            id=excluded.id,
            version=excluded.version,
            required_extensions=excluded.required_extensions,
            summary=excluded.summary",
        params![
            package.digest,
            package.manifest.id,
            package.manifest.version,
            required_extensions,
            summary.to_string(),
        ],
    )
    .map_err(storage)?;
    Ok(())
}

impl DomainPackages {
    /// The deployment operator supplies this profile outside of the signed ZIP.
    pub fn development_profile(r: &Value) -> Result<Value> {
        let path = std::env::var_os("DEVDESK_EXECUTION_PROFILE")
            .ok_or_else(|| err("capability_denied", "开发态缺少受信能力配置"))?;
        let bytes =
            std::fs::read(path).map_err(|_| err("capability_denied", "无法读取能力配置"))?;
        let profiles: Value = serde_json::from_slice(&bytes)
            .map_err(|_| err("capability_denied", "无效的能力配置"))?;
        let profile = if profiles["services"].is_object() {
            profiles["services"][r["service"].as_str().ok_or_else(|| invalid("服务缺失"))?].clone()
        } else {
            profiles
        };
        if profile["service"] != r["service"]
            || profile["version"] != r["version"]
            || profile["project_id"]
                .as_str()
                .is_some_and(|p| r["project_id"].is_string() && r["project_id"] != p)
            || !profile["authorized_digests"]
                .as_array()
                .is_some_and(|a| a.contains(&r["digest"]))
        {
            return Err(err("capability_denied", "制品摘要或调用范围未经授权"));
        }
        if let Some(path) = profile.get("withdrawals_file") {
            let bytes = std::fs::read(path.as_str().ok_or_else(|| invalid("缺少撤权策略"))?)
                .map_err(|_| err("capability_denied", "无法读取撤权清单"))?;
            let revoked: Value =
                serde_json::from_slice(&bytes).map_err(|_| invalid("无效的撤权策略"))?;
            if revoked["version"] != 1
                || revoked["digests"]
                    .as_array()
                    .is_some_and(|a| a.contains(&r["digest"]))
                || revoked["grants"].as_array().is_some_and(|a| {
                    a.iter().any(|item| {
                        profile["capability_snapshot"]["grants"]
                            .as_array()
                            .is_some_and(|all| all.contains(item))
                    })
                })
                || revoked["key_ids"].as_array().is_some_and(|a| {
                    profile["trusted_keys"]
                        .as_array()
                        .is_some_and(|keys| keys.iter().any(|k| a.contains(&k["key_id"])))
                })
            {
                return Err(err("capability_denied", "已撤销执行权限"));
            }
        }
        Ok(profile)
    }

    pub fn preflight_service(r: &Value, inventory: &Value) -> Result<()> {
        use devdesk_core::service_runtime::capability;
        let contract = &r["contract"];
        let profile = Self::development_profile(r)?;
        capability::authorize(
            inventory,
            &profile["capability_snapshot"],
            devdesk_core::extension_runtime::now(),
        )?;
        let d = capability::declaration(contract);
        for role in d["roles"].as_array().into_iter().flatten() {
            let role = role.as_str().ok_or_else(|| invalid("岗位无效"))?;
            capability::agent(contract, role, &profile["agents"][role])?;
            if !profile["development_receipts"][role].is_array() {
                return Err(err("capability_denied", "开发态缺少已冻结的模型回执"));
            }
        }
        Ok(())
    }
}
