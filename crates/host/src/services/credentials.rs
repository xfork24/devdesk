//! Token lifecycle beyond issue and revoke: rotation with an overlap window, and a coarse
//! `last_used_at` so an operator can tell when the old token has stopped being used.
use super::*;

/// How long a grant's `last_used_at` may lag behind real use. A write per request would turn
/// every read into a ledger write.
pub(super) const TOUCH_INTERVAL_MS: u64 = 60_000;
const DEFAULT_OVERLAP_SECONDS: u64 = 3600;
const MAX_OVERLAP_SECONDS: u64 = 86_400;

pub(super) fn touch(db: &mut Ledger, secret: &str) -> Result<()> {
    let stale = |g: &Value| {
        g["last_used_at"]
            .as_u64()
            .is_none_or(|t| now().saturating_sub(t) >= TOUCH_INTERVAL_MS)
    };
    match db.read().get("grant", secret)? {
        Some(g) if !g.is_null() && stale(&g) => {}
        _ => return Ok(()),
    }
    db.write(|tx| {
        // Re-read inside the writer: a revoke between the two must stay a revoke.
        if let Some(mut g) = tx.get("grant", secret)?.filter(|g| !g.is_null()) {
            g["last_used_at"] = json!(now());
            tx.put("grant", secret, &g)?;
        }
        Ok(())
    })
}

/// Issue a replacement for `grant_id` with the same subject, source, role and organization,
/// and shorten the old grant to the overlap window. Both work during the overlap.
pub(super) fn rotate(tx: &Tx<'_>, scope: &str, p: &Value) -> Result<Value> {
    let old_id = text(p, "grant_id")?;
    let mut old = tx
        .get("grant", old_id)?
        .filter(|g| !g.is_null() && g["scope"] == scope)
        .ok_or_else(denied)?;
    let at = now();
    require(
        old["expires_at"].as_u64().unwrap_or(0) > at,
        "令牌已过期，请重新签发",
    )?;
    require(old["rotated_to"].is_null(), "该令牌已经轮换过")?;
    grantable_role(text(&old, "role")?)?;
    let overlap = p["overlap_seconds"]
        .as_u64()
        .unwrap_or(DEFAULT_OVERLAP_SECONDS)
        .min(MAX_OVERLAP_SECONDS);
    let ttl = p["ttl_seconds"]
        .as_u64()
        .unwrap_or(86_400)
        .clamp(1, 2_592_000);
    let token = format!("ds_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let key = hash(&token);
    let mut fresh = old.clone();
    fresh["expires_at"] = json!(at + ttl * 1000);
    fresh["created_at"] = json!(at);
    fresh["rotated_from"] = json!(old_id);
    fresh["last_used_at"] = Value::Null;
    let old_expires = old["expires_at"]
        .as_u64()
        .unwrap_or(0)
        .min(at + overlap * 1000);
    old["expires_at"] = json!(old_expires);
    old["rotated_to"] = json!(key);
    tx.put("grant", &key, &fresh)?;
    tx.put("grant", old_id, &old)?;
    Ok(
        json!({"grant_id":key,"token":token,"expires_at":fresh["expires_at"],
        "previous_grant_id":old_id,"previous_expires_at":old_expires}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(db: &mut Ledger, scope: &str, role: &str, expires_in: u64) -> (String, Value) {
        let key = hash(&format!("token-{role}-{expires_in}"));
        let grant = json!({"scope":scope,"subject":"site","source":"web","role":role,
            "expires_at":now()+expires_in,"organization":null});
        db.write(|tx| tx.put("grant", &key, &grant)).unwrap();
        (key, grant)
    }

    #[test]
    fn rotation_overlaps_then_the_old_token_stops_authorizing() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut db = Ledger::open(&w)?;
        let (old, _) = issue(&mut db, "s", "requester", 7 * 24 * 3_600_000);
        let out = db.write(|tx| rotate(tx, "s", &json!({"grant_id":old,"overlap_seconds":120})))?;
        let new = out["grant_id"].as_str().unwrap().to_owned();
        assert!(out["token"].as_str().unwrap().starts_with("ds_"));
        assert_ne!(new, old);
        let tx = db.read();
        let (o, n) = (
            tx.get("grant", &old)?.unwrap(),
            tx.get("grant", &new)?.unwrap(),
        );
        assert!(
            o["expires_at"].as_u64().unwrap() <= now() + 120_000,
            "old token shortened"
        );
        assert_eq!(o["rotated_to"], new);
        assert_eq!(n["rotated_from"], old);
        for field in ["subject", "source", "role", "scope"] {
            assert_eq!(o[field], n[field], "{field} carries over");
        }
        drop(tx);
        let again = db
            .write(|tx| rotate(tx, "s", &json!({"grant_id":old})))
            .err()
            .expect("a grant rotates once");
        assert!(again.message.contains("轮换"));
        Ok(())
    }

    #[test]
    fn rotation_never_crosses_scopes_or_resurrects_a_token() -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut db = Ledger::open(&w)?;
        let (g, _) = issue(&mut db, "s", "requester", 3_600_000);
        let elsewhere = db.write(|tx| rotate(tx, "other-scope", &json!({"grant_id":g})));
        assert_eq!(
            elsewhere.err().expect("other scope").code,
            "permission_denied"
        );
        db.write(|tx| tx.put("grant", &g, &Value::Null))?;
        assert!(
            db.write(|tx| rotate(tx, "s", &json!({"grant_id":g})))
                .is_err(),
            "revoked"
        );
        let (expired, _) = {
            let key = hash(&"expired");
            let grant =
                json!({"scope":"s","subject":"a","source":"b","role":"requester","expires_at":1});
            db.write(|tx| tx.put("grant", &key, &grant))?;
            (key, grant)
        };
        assert!(
            db.write(|tx| rotate(tx, "s", &json!({"grant_id":expired})))
                .is_err(),
            "expired"
        );
        let (signer, _) = issue(&mut db, "s", "approver", 3_600_000);
        let refused = db
            .write(|tx| rotate(tx, "s", &json!({"grant_id":signer})))
            .err()
            .unwrap();
        assert!(
            refused.message.contains("Host"),
            "signing roles cannot be carried over"
        );
        Ok(())
    }

    #[test]
    fn last_used_is_recorded_at_most_once_per_interval_and_never_revives_a_revoked_grant()
    -> Result<()> {
        let dir = tempfile::tempdir().unwrap();
        let w = Workspace::open_with_adapters(dir.path(), crate::test_runtime::adapters())?;
        let mut db = Ledger::open(&w)?;
        let (g, _) = issue(&mut db, "s", "requester", 3_600_000);
        assert!(
            db.read()
                .get("grant", &g)?
                .unwrap()
                .get("last_used_at")
                .is_none()
        );
        touch(&mut db, &g)?;
        let first = db.read().get("grant", &g)?.unwrap()["last_used_at"]
            .as_u64()
            .unwrap();
        touch(&mut db, &g)?;
        assert_eq!(
            db.read().get("grant", &g)?.unwrap()["last_used_at"],
            first,
            "within the interval"
        );
        db.write(|tx| tx.put("grant", &g, &Value::Null))?;
        touch(&mut db, &g)?;
        assert!(
            db.read().get("grant", &g)?.unwrap().is_null(),
            "still revoked"
        );
        Ok(())
    }
}
