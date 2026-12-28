//! The finished history of a request, kept as one JSON document in the object store. The document
//! is cut into segments, so a long history has no limit. A job that fails waits for its next turn
//! and holds up no other.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};

const SEGMENT: usize = 8 << 20;

/// The digest and the size of a document that goes by in pieces.
#[derive(Default)]
pub(super) struct Sum {
    digest: Sha256,
    size: u64,
}
impl Sum {
    pub fn add(&mut self, bytes: &[u8]) {
        self.digest.update(bytes);
        self.size += bytes.len() as u64;
    }
    pub fn digest(&self) -> String {
        format!("{:x}", self.digest.clone().finalize())
    }
}

struct Document<'a> {
    c: &'a Cluster,
    open: Vec<u8>,
    sum: Sum,
    segments: Vec<Value>,
}

impl<'a> Document<'a> {
    fn new(c: &'a Cluster) -> Self {
        Self {
            c,
            open: vec![],
            sum: Sum::default(),
            segments: vec![],
        }
    }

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
        self.sum.add(bytes);
        self.segments
            .push(json!({"sha256":stage.digest,"size":bytes.len()}));
        Ok(())
    }

    /// Where the document is. Several segments are listed.
    fn finish(mut self) -> Outcome<Value> {
        let last = std::mem::take(&mut self.open);
        self.seal(&last)?;
        let mut entry = json!({"size":self.sum.size,"sha256":self.sum.digest()});
        if self.segments.len() > 1 {
            entry["segments"] = json!(self.segments);
        }
        Ok(entry)
    }
}

/// The digests of the objects a document consists of.
pub(super) fn parts(entry: &Value) -> Outcome<Vec<&str>> {
    match entry["segments"].as_array() {
        Some(parts) => parts.iter().map(|part| text(part, "sha256")).collect(),
        None => Ok(vec![text(entry, "sha256")?]),
    }
}

/// Composes the history up to the terminal event and returns its last revision.
fn compose(c: &Cluster, job: &Value, add: &mut dyn FnMut(&[u8]) -> Outcome<()>) -> Outcome<u64> {
    let key = text(job, "id")?;
    // Legacy queued jobs have no explicit upper bound. Their first terminal event is still
    // authoritative.
    let through = job["through"].as_u64();
    add(format!("{{\"request_id\":{},\"events\":[", json!(key)).as_bytes())?;
    let mut revision = 0;
    loop {
        let page = c.db.read(|t| t.history(key, revision as i64, true))?;
        checked(!page.is_empty(), "archive_changed")?;
        for event in page {
            let comma = if revision == 0 { "" } else { "," };
            add(format!("{comma}{event}").as_bytes())?;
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
                add(b"]}")?;
                return Ok(revision);
            }
        }
    }
}

/// The digest of the document as the store would give it today.
pub(super) fn again(c: &Cluster, entry: &Value) -> Outcome<String> {
    let job = json!({"id":entry["id"],"through":entry["revision"]});
    let mut sum = Sum::default();
    compose(c, &job, &mut |bytes| {
        sum.add(bytes);
        Ok(())
    })?;
    Ok(sum.digest())
}

/// Files the records of a request beside its history.
pub(super) fn store(c: &Cluster, id: &str, records: &str) -> Outcome<Value> {
    let mut document = Document::new(c);
    document.add(format!("{{\"request_id\":{},\"records\":", json!(id)).as_bytes())?;
    document.add(records.as_bytes())?;
    document.add(b"}")?;
    document.finish()
}

fn file(c: &Cluster, job: &Value) -> Outcome<()> {
    let key = text(job, "id")?;
    let mut document = Document::new(c);
    let revision = compose(c, job, &mut |bytes| document.add(bytes))?;
    let mut entry = document.finish()?;
    entry["id"] = json!(key);
    entry["revision"] = json!(revision);
    c.db.shared(|t| {
        let current = t.get("request", key)?;
        checked(
            terminal(&current)
                && current["revision"].as_u64() >= Some(revision)
                && t.get("archive", key)? == *job,
            "archive_changed",
        )?;
        entry["ended_at"] = json!(t.last_event_at(key)?);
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
        let mut job = t.get("archive", key)?;
        if job["sha256"].is_string() {
            return Ok(None);
        }
        job["node"] = json!(c.node);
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
        let _about = c.about(Some(key));
        journal::failed(Warn, "archive.failed", &code, json!({}));
        c.db.shared(|t| {
            coordination::postpone(c, t, "archive", key, &code, 1_000, 300_000).map(|_| ())
        })?;
    }
    Ok(true)
}

/// The answer about a request, or about a part of it, that is only in the archive.
pub(super) fn instead(
    t: &mut Tx,
    r: &Value,
    id: &str,
    actor: &Value,
    method: &str,
    p: &Value,
) -> Outcome<Option<Value>> {
    let events = method == "service.events";
    if !r.is_null() && !events {
        return Ok(None);
    }
    let entry = t.peek("archive", id)?;
    let gone = &entry["compacted"];
    if gone.is_null() {
        return Ok(None);
    }
    if !r.is_null() {
        // The record stayed for its ledger. Later events may have been added to it.
        let after = p["cursor"].as_u64().unwrap_or(0);
        checked(Some(after) >= gone["events"].as_u64(), "request_archived")?;
        return Ok(None);
    }
    let admin = actor["role"] == "admin";
    if admin && method == "service.archive" {
        return Ok(Some(entry));
    }
    let owner = actor["role"] == "requester" && actor["principal"] == gone["owner"];
    if admin || owner {
        return Err("request_archived".into());
    }
    Ok(None)
}

/// What `service.archive` returns. A document of several segments is read one by one. The records
/// that belonged to a request are a document of their own.
pub(super) fn read(c: &Cluster, mut entry: Value, p: &Value) -> Outcome<Value> {
    if p["document"] == "records" {
        entry = entry["compacted"]["records"].clone();
        checked(entry.is_object(), "not_archived")?;
    }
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
