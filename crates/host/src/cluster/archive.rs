//! The finished history of a request, kept as one JSON document in the object store. The document
//! is cut into segments, so a long history has no limit. A job that fails waits for its next turn
//! and holds up no other.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};

const SEGMENT: usize = 8 << 20;

struct Document<'a> {
    c: &'a Cluster,
    open: Vec<u8>,
    digest: Sha256,
    size: u64,
    segments: Vec<Value>,
}

impl Document<'_> {
    fn add(&mut self, bytes: &[u8]) -> Outcome<()> {
        self.open.extend_from_slice(bytes);
        while self.open.len() > SEGMENT {
            let rest = self.open.split_off(SEGMENT);
            let full = std::mem::replace(&mut self.open, rest);
            self.seal(&full)?;
        }
        Ok(())
    }

    /// Pinned at once: a long document takes longer than a reservation lives. A repeated run
    /// writes the same bytes and finds them there.
    fn seal(&mut self, bytes: &[u8]) -> Outcome<()> {
        let stage = self.c.stage(bytes)?;
        self.c.db.shared(|t| stage.pin(t))?;
        self.digest.update(bytes);
        self.size += bytes.len() as u64;
        self.segments
            .push(json!({"sha256":stage.digest,"size":bytes.len()}));
        Ok(())
    }

    fn finish(mut self, key: &str, revision: u64) -> Outcome<Value> {
        let last = std::mem::take(&mut self.open);
        self.seal(&last)?;
        let mut entry = json!({"id":key,"revision":revision,"size":self.size,
            "sha256":format!("{:x}", self.digest.finalize())});
        if self.segments.len() > 1 {
            entry["segments"] = json!(self.segments);
        }
        Ok(entry)
    }
}

/// Writes the history up to the terminal event and returns its record.
fn write(c: &Cluster, job: &Value) -> Outcome<Value> {
    let key = text(job, "id")?;
    // Legacy queued jobs have no explicit upper bound. Their first terminal event is still
    // authoritative.
    let through = job["through"].as_u64();
    let mut document = Document {
        c,
        open: vec![],
        digest: Sha256::new(),
        size: 0,
        segments: vec![],
    };
    document.add(format!("{{\"request_id\":{},\"events\":[", json!(key)).as_bytes())?;
    let mut revision = 0;
    loop {
        let page = c.db.read(|t| t.history(key, revision as i64, true))?;
        checked(!page.is_empty(), "archive_changed")?;
        for event in page {
            let comma = if revision == 0 { "" } else { "," };
            document.add(format!("{comma}{event}").as_bytes())?;
            revision += 1;
            let last = match through {
                Some(limit) => event["revision"] == limit,
                None => terminal(&event),
            };
            if last {
                checked(
                    terminal(&event) && event["revision"] == revision,
                    "archive_changed",
                )?;
                document.add(b"]}")?;
                return document.finish(key, revision);
            }
        }
    }
}

fn file(c: &Cluster, job: &Value) -> Outcome<()> {
    let key = text(job, "id")?;
    let entry = write(c, job)?;
    c.db.shared(|t| {
        let current = t.get("request", key)?;
        checked(
            terminal(&current)
                && current["revision"].as_u64() >= entry["revision"].as_u64()
                && t.get("archive", key)? == *job,
            "archive_changed",
        )?;
        t.put("archive", key, &entry, None)
    })
}

/// Every Control hears of a job at the same moment, so one of them takes it for as long as a lease
/// lasts. If that one ends or is slower, another writes the same document again.
fn take(c: &Cluster) -> Outcome<Option<Value>> {
    if c.db.read(|t| t.ready("archive"))?.is_empty() {
        return Ok(None);
    }
    c.db.shared(|t| {
        t.turn("archive")?;
        let Some(due) = t.ready("archive")?.into_iter().next() else {
            return Ok(None);
        };
        let key = text(&due, "id")?;
        t.get("request", key)?;
        let job = t.get("archive", key)?;
        if job["sha256"].is_string() {
            return Ok(None);
        }
        t.put("archive", key, &job, Some(t.now + c.ttl))?;
        Ok(Some(job))
    })
}

/// Files one job that is due. Says whether there was one.
pub(super) fn poll(c: &Cluster) -> Outcome<bool> {
    let Some(job) = take(c)? else {
        return Ok(false);
    };
    if let Err(code) = file(c, &job) {
        let key = text(&job, "id")?;
        eprintln!("archive of {key}: {code}");
        c.db.shared(|t| {
            coordination::postpone(t, "archive", key, &code, 1_000, 300_000).map(|_| ())
        })?;
    }
    Ok(true)
}

/// What `service.archive` returns. A document of several segments is read one by one.
pub(super) fn read(c: &Cluster, mut entry: Value, p: &Value) -> Outcome<Value> {
    if !entry["sha256"].is_string() || p["metadata_only"] == true {
        return Ok(entry);
    }
    let digest = match (&p["segment"], &entry["segments"]) {
        (Value::Null, Value::Null) => text(&entry, "sha256")?,
        (Value::Null, _) => return Ok(entry),
        (at, Value::Null) if *at == 0 => text(&entry, "sha256")?,
        (at, segments) => {
            let at = at.as_u64().ok_or("invalid_segment")? as usize;
            let found = segments.get(at).ok_or("invalid_segment")?;
            text(found, "sha256")?
        }
    };
    let content = c.read_object(digest)?;
    entry["content_base64"] = json!(STANDARD.encode(content));
    Ok(entry)
}
