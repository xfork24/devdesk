//! A PUT is provisional until its exact generation is pinned by the caller's
//! reference commit. Pinned content may still back a checkpoint, backup or
//! compensator, so this collector only reclaims never-published generations.
use super::*;

const RESERVATION_MS: u64 = 300_000;
const RETRY_MS: u64 = 90_000;

pub(super) struct Stage {
    pub(super) digest: String,
    physical: String,
}

impl Stage {
    fn reserve(t: &mut Tx, digest: String, size: u64, cfg: &Value) -> Outcome<Self> {
        let current = t.get("object", &digest)?;
        let physical = match current["state"].as_str() {
            Some("reserved" | "pinned") => text(&current, "physical")?.to_owned(),
            Some("retired") | None if current["state"] == "retired" || current.is_null() => {
                hash(&("generation/v1", &digest, id()))
            }
            _ => return Err("invalid_object_generation".into()),
        };
        if current["state"] != "pinned" {
            if current["state"] != "reserved" {
                coordination::capacity(t, cfg, "bytes", size)?;
            }
            let until = t.now + RESERVATION_MS;
            t.put(
                "object",
                &digest,
                &json!({"digest":digest, "physical":physical,
                    "state":"reserved", "until":until,"size":size}),
                Some(until),
            )?;
        }
        Ok(Self { digest, physical })
    }

    pub(super) fn pin(&self, t: &mut Tx) -> Outcome<()> {
        let mut o = t.get("object", &self.digest)?;
        checked(o["physical"] == self.physical, "stale_object_generation")?;
        if o["state"] == "pinned" {
            if o["referenced"] == true {
                return Ok(());
            }
            // Published again, so its time starts again.
            o["pinned_at"] = json!(t.now);
            return t.put("object", &self.digest, &o, None);
        }
        checked(
            o["state"] == "reserved" && o["until"].as_u64().is_some_and(|u| u > t.now),
            "stale_object_generation",
        )?;
        o["state"] = json!("pinned");
        o["pinned_at"] = json!(t.now);
        t.put("object", &self.digest, &o, None)
    }
}

impl Cluster {
    pub(super) fn stage(&self, bytes: &[u8]) -> Outcome<Stage> {
        let digest = devdesk_domain::MaterialRef::digest(bytes);
        let stage = self
            .db
            .shared(|t| Stage::reserve(t, digest, bytes.len() as u64, &self.cfg))?;
        self.objects.seal(&stage.physical, bytes)?;
        if let Some(mirror) = &self.mirror {
            mirror.seal(&stage.physical, bytes)?;
        }
        Ok(stage)
    }

    pub(super) fn read_object(&self, digest: &str) -> Outcome<Vec<u8>> {
        let (v, marked) = self.db.read(|t| {
            let marked = !t.get("object_degraded", digest)?.is_null();
            Ok((t.get("object", digest)?, marked))
        })?;
        // Legacy archives live under the digest itself and are never swept.
        let address = if v["state"] == "pinned" {
            text(&v, "physical")?
        } else {
            digest
        };
        let primary = self.objects.read(address, digest);
        let Some(mirror) = &self.mirror else {
            return primary;
        };
        let other = mirror.read(address, digest);
        let degraded = match (&primary, &other) {
            (Ok(_), Ok(_)) => false,
            (Ok(data), Err(_)) => mirror.seal(address, data).is_err(),
            (Err(_), Ok(data)) => self.objects.seal(address, data).is_err(),
            _ => true,
        };
        if degraded || marked {
            self.db.shared(|t| {
                let state = json!({"at":t.now,"missing":degraded,"node":self.node});
                t.put("object_degraded", digest, &state, None)
            })?;
        }
        primary.or(other)
    }

    /// What each place holds of a published object. All of them have to hold it.
    pub(super) fn copies(&self, digest: &str) -> Outcome<Vec<Vec<u8>>> {
        let row = self.db.read(|t| t.get("object", digest))?;
        checked(row["state"] == "pinned", "object_unavailable")?;
        let address = text(&row, "physical")?;
        [Some(&self.objects), self.mirror.as_ref()]
            .into_iter()
            .flatten()
            .map(|place| place.read(address, digest))
            .collect()
    }

    fn retire(t: &mut Tx) -> Outcome<()> {
        for due in t.ready("object")? {
            let digest = text(&due, "digest")?;
            let mut obj = t.get("object", digest)?;
            // Published or reserved again since it was listed.
            if obj["state"] != "reserved" || obj["until"].as_u64().is_none_or(|u| u > t.now) {
                continue;
            }
            obj["state"] = json!("retired");
            obj["retired_at"] = json!(t.now);
            t.put("object", digest, &obj, None)?;
            t.put("object.gc", text(&obj, "physical")?, &obj, Some(t.now))?;
        }
        Ok(())
    }

    pub(super) fn collect(&self) -> Outcome<()> {
        let batch = self.db.shared(|t| {
            t.turn("collect")?;
            Self::retire(t)?;
            let mut jobs = t.ready("object.gc")?;
            jobs.truncate(4);
            for job in &mut jobs {
                job["attempt"] = json!(id());
                t.put(
                    "object.gc",
                    text(job, "physical")?,
                    job,
                    Some(t.now + RETRY_MS),
                )?;
            }
            Ok(jobs)
        })?;
        for mut job in batch {
            let physical = text(&job, "physical")?.to_owned();
            checked(
                job["state"] == "retired" && job["digest"] != physical,
                "invalid_gc_job",
            )?;
            self.objects.delete_generation(&physical)?;
            if let Some(mirror) = &self.mirror {
                mirror.delete_generation(&physical)?;
            }
            self.db.shared(|t| {
                t.turn("collect")?;
                let current = t.get("object.gc", &physical)?;
                if job["attempt"] == current["attempt"] {
                    job["state"] = json!("deleted");
                    job["deleted_at"] = json!(t.now);
                    t.put("object.gc", &physical, &job, None)?;
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn exercise_gc(c: &Cluster) {
    let raw = b"provisional";
    let old = c.stage(raw).unwrap();
    // A valid reservation and a committed reference both block reclamation.
    let live = c.stage(b"committed").unwrap();
    c.db.write(|t| {
        live.pin(t)?;
        Cluster::retire(t)?;
        assert_eq!(t.get("object", &live.digest)?["state"], "pinned");
        assert_eq!(t.get("object", &old.digest)?["state"], "reserved");
        let mut row = t.get("object", &old.digest)?;
        row["until"] = json!(t.now);
        t.put("object", &old.digest, &row, Some(t.now))?;
        Cluster::retire(t)
    })
    .unwrap();
    assert_eq!(
        c.db.write(|t| old.pin(t)).unwrap_err(),
        "stale_object_generation"
    );
    // Upload the same bytes before the physical DELETE. It must address
    // a different object, even if a delayed old deletion is delivered twice.
    let new = c.stage(raw).unwrap();
    assert_ne!(old.physical, new.physical);
    c.db.write(|t| new.pin(t)).unwrap();
    c.collect().unwrap();
    assert!(c.objects.read(&old.physical, &old.digest).is_err());
    assert_eq!(
        c.db.write(|t| old.pin(t)).unwrap_err(),
        "stale_object_generation"
    );
    c.objects.delete_generation(&old.physical).unwrap();
    assert_eq!(c.read_object(&new.digest).unwrap(), raw);
    assert_eq!(c.read_object(&live.digest).unwrap(), b"committed");
}
