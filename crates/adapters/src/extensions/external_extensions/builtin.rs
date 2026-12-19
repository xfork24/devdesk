//! Extensions that ship with the Host.
//!
//! A release puts signed bundles in `extensions/` next to the Host binary. They are enabled when
//! the Host starts, with no operator review, because the release key that signed them was
//! compiled into this binary (`DEVDESK_BUILTIN_EXTENSION_KEYS` at build time): the publisher of
//! the Host is the approver. A bundle that is missing, changed, signed by another key, or that
//! fails its handshake is skipped and reported, and the Host starts without it; the work it
//! would have served then runs the way it did before the extension existed.
//!
//! An operator can switch one off, which survives restarts, and an extension an operator
//! registered under the same id always wins over the bundled one.
use super::*;
use rusqlite::{OptionalExtension, params};

pub(crate) const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS builtin_extensions (
        id TEXT PRIMARY KEY, disabled INTEGER NOT NULL DEFAULT 0,
        status TEXT NOT NULL, reason TEXT, version INTEGER, review_json TEXT,
        updated_at INTEGER NOT NULL
    );";

/// The release keys of this build: a JSON array of `{key_id, publisher, public_key}`.
fn embedded_keys() -> Vec<TrustedKey> {
    let Some(text) = option_env!("DEVDESK_BUILTIN_EXTENSION_KEYS") else {
        return Vec::new();
    };
    parse_keys(text).unwrap_or_else(|error| {
        // A malformed key must not look like "no bundled extensions" in a release.
        eprintln!(
            "内置扩展发布密钥无效，已忽略所有内置扩展：{}",
            error.message
        );
        Vec::new()
    })
}

pub(crate) fn parse_keys(text: &str) -> Result<Vec<TrustedKey>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Key {
        key_id: String,
        publisher: String,
        public_key: String,
    }
    let keys: Vec<Key> = serde_json::from_str(text)
        .map_err(|_| err("invalid_params", "内置扩展发布密钥格式无效"))?;
    keys.into_iter()
        .map(|key| {
            crate::domain_packages::signature::decode_public_key(&key.public_key)?;
            Ok(TrustedKey {
                key_id: key.key_id,
                publisher: key.publisher,
                public_key: key.public_key,
                added_at: 0,
            })
        })
        .collect()
}

/// Where this Host looks for bundles, and the keys it trusts for them. `DEVDESK_BUILTIN_EXTENSIONS`
/// moves the directory (the keys cannot be moved: they are part of the binary).
pub(crate) fn default_source() -> Option<(PathBuf, Vec<TrustedKey>)> {
    let keys = embedded_keys();
    if keys.is_empty() {
        return None;
    }
    let dir = std::env::var_os("DEVDESK_BUILTIN_EXTENSIONS")
        .map(PathBuf::from)
        .or_else(|| Some(std::env::current_exe().ok()?.parent()?.join("extensions")))
        .filter(|dir| dir.is_dir())?;
    Some((dir, keys))
}

fn record(
    db: &Connection,
    id: &str,
    status: &str,
    reason: Option<&str>,
    version: Option<u32>,
    review: Option<&Value>,
) -> Result<()> {
    db.execute(
        "INSERT INTO builtin_extensions(id,status,reason,version,review_json,updated_at)
         VALUES (?1,?2,?3,?4,?5,unixepoch())
         ON CONFLICT(id) DO UPDATE SET status=excluded.status,reason=excluded.reason,
            version=excluded.version,review_json=excluded.review_json,updated_at=excluded.updated_at",
        params![id, status, reason, version, review.map(Value::to_string)],
    )
    .map_err(storage)?;
    Ok(())
}

/// Enables every bundle in `dir` that `anchors` vouch for. Never fails the Host's start.
pub(crate) fn enable_bundled(db: &Connection, owner: &Path, dir: &Path, anchors: &[TrustedKey]) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut bundles: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.join("extension.json").is_file())
        .collect();
    bundles.sort();
    for path in bundles {
        // Named by its directory until it has been read; the manifest id replaces that.
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("?")
            .to_owned();
        let outcome = (|| -> Result<(String, Option<Value>)> {
            let verified = verify_bundle(&path, anchors)?;
            let id = verified.manifest.id.clone();
            let disabled: bool = db
                .query_row(
                    "SELECT disabled FROM builtin_extensions WHERE id=?1",
                    [&id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(storage)?
                .unwrap_or(false);
            if disabled {
                return Ok((id, None));
            }
            let registered: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM external_extensions WHERE id=?1)",
                    [&id],
                    |row| row.get(0),
                )
                .map_err(storage)?;
            if registered {
                return Err(err(
                    "operator_registered",
                    "运营者已登记同名扩展，沿用运营者的选择",
                ));
            }
            authorize_bundle(&verified, Some(&verified.review_digest), true)?;
            let instance = build_instance(&verified)?;
            let version = verified.manifest.version;
            let review = registry::activate(Some(owner), verified, instance, |_| Ok(()))?;
            record(db, &id, "active", None, Some(version), Some(&review))?;
            Ok((id, Some(review)))
        })();
        match outcome {
            Ok((id, None)) => {
                let _ = record(db, &id, "disabled", None, None, None);
            }
            Ok((_, Some(_))) => {}
            Err(error) => {
                let status = if error.code == "operator_registered" {
                    "operator"
                } else {
                    "degraded"
                };
                let _ = record(db, &name, status, Some(&error.code), None, None);
            }
        }
    }
}

/// Switches a bundled extension off. The choice outlives restarts.
pub(crate) fn disable(db: &Connection, owner: &Path, id: &str) -> Result<bool> {
    let known: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM builtin_extensions WHERE id=?1)",
            [id],
            |row| row.get(0),
        )
        .map_err(storage)?;
    if !known {
        return Ok(false);
    }
    registry::deactivate(owner, id, || {
        db.execute(
            "UPDATE builtin_extensions SET disabled=1,status='disabled',reason=NULL,
             updated_at=unixepoch() WHERE id=?1",
            [id],
        )
        .map_err(storage)?;
        Ok(())
    })?;
    Ok(true)
}

/// Clears the operator's switch-off; the extension is enabled again at the next start.
pub(crate) fn clear_disabled(db: &Connection, id: &str) -> Result<bool> {
    Ok(db
        .execute(
            "UPDATE builtin_extensions SET disabled=0,updated_at=unixepoch() WHERE id=?1 AND disabled=1",
            [id],
        )
        .map_err(storage)?
        > 0)
}

pub(crate) fn list(db: &Connection) -> Result<Vec<Value>> {
    let mut query = db
        .prepare("SELECT id,status,reason,version,review_json FROM builtin_extensions ORDER BY id")
        .map_err(storage)?;
    let rows = query
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<u32>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .map_err(storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(storage)?;
    Ok(rows
        .into_iter()
        .map(|(id, status, reason, version, review)| {
            json!({"id":id,"builtin":true,"status":status,"degraded_reason":reason,
                "version":version,
                "review":review.and_then(|text| serde_json::from_str::<Value>(&text).ok())})
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_of_the_build_environment_are_the_ones_compiled_in() {
        // Run with DEVDESK_BUILTIN_EXTENSION_KEYS set to see a release's path; unset, none.
        assert_eq!(
            embedded_keys().len(),
            option_env!("DEVDESK_BUILTIN_EXTENSION_KEYS")
                .map_or(0, |text| parse_keys(text).unwrap().len())
        );
        assert_eq!(
            default_source().is_some(),
            option_env!("DEVDESK_BUILTIN_EXTENSION_KEYS").is_some()
                && (std::env::var_os("DEVDESK_BUILTIN_EXTENSIONS").is_some()
                    || std::env::current_exe()
                        .unwrap()
                        .parent()
                        .unwrap()
                        .join("extensions")
                        .is_dir())
        );
    }

    #[test]
    fn release_keys_are_parsed_strictly() {
        let key = r#"[{"key_id":"release","publisher":"DevDesk","public_key":"xg1k9fvFraxHNtB0TAM+EXa2xexqr9OhtyfQoO7txyg="}]"#;
        let keys = parse_keys(key).unwrap();
        assert_eq!(
            (keys[0].key_id.as_str(), keys[0].publisher.as_str()),
            ("release", "DevDesk")
        );
        assert!(parse_keys("[]").unwrap().is_empty());
        for bad in [
            "not json",
            r#"[{"key_id":"release","publisher":"DevDesk","public_key":"AAAA"}]"#,
            r#"[{"key_id":"release","publisher":"DevDesk","public_key":"xg1k9fvFraxHNtB0TAM+EXa2xexqr9OhtyfQoO7txyg=","extra":1}]"#,
        ] {
            assert!(parse_keys(bad).is_err(), "{bad}");
        }
    }
}
