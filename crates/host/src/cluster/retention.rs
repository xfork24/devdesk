//! Reduces requests that ended long ago to their archive, and gives up files nobody uses. Nothing
//! happens without a policy of the deployment. The order never changes: file everything, read it
//! back from every copy, sign what will be missing, and only then remove it in one transaction. A
//! process that ends anywhere in between leaves files behind that a later turn uses or collects.
use super::*;
use devdesk_adapters::service_cluster::Seal;
use devdesk_domain::MaterialRef;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::Instant,
};

pub(super) const KIND: &str = "retention";
const REQUESTS: &str = "requests";
const FILES: &str = "files";
const HOUR: u64 = 3_600_000;
const BATCH: i64 = 64;
/// How many requests are filed and read back side by side. Only their removal is one at a time.
const SIDE_BY_SIDE: usize = 4;
/// How many files the functions of the schema look at in one call.
const PAGE: usize = 1024;

pub(super) struct Policy {
    revision: i64,
    /// How long a request stays whole after its last event.
    window: u64,
    files: Option<u64>,
    seal: Seal,
    /// What the store keeps about it.
    declared: Value,
}

impl Policy {
    pub fn of(cfg: &Value) -> Outcome<Option<Self>> {
        let Some(given) = cfg.get("retention") else {
            return Ok(None);
        };
        let known = [
            "revision",
            "finished_ms",
            "repeat_ms",
            "objects_ms",
            "signing_key",
        ];
        let fields = given.as_object().ok_or("invalid_retention")?;
        checked(
            fields.keys().all(|k| known.contains(&k.as_str())),
            "invalid_retention",
        )?;
        let number = |key: &str| {
            given[key]
                .as_u64()
                .filter(|n| (1..=i64::MAX as u64 / 2).contains(n))
                .ok_or("invalid_retention")
        };
        let files = given.get("objects_ms").map(|_| number("objects_ms"));
        let seal = given["signing_key"]
            .as_str()
            .and_then(Seal::new)
            .ok_or("invalid_retention")?;
        let (finished, repeat) = (number("finished_ms")?, number("repeat_ms")?);
        let files = files.transpose()?;
        let mut declared = json!({"finished_ms":finished,"repeat_ms":repeat,
            "public_key":seal.public_key()});
        if let Some(files) = files {
            declared["objects_ms"] = json!(files);
        }
        Ok(Some(Self {
            revision: number("revision")? as i64,
            window: finished.max(repeat),
            files,
            seal,
            declared,
        }))
    }
}

impl Policy {
    /// Whether the configuration and the scope mean the same policy.
    pub fn is_active(cfg: &Value, active: &Value) -> Outcome<bool> {
        Ok(Self::of(cfg)?.is_none_or(|own| {
            active.is_null()
                || active["revision"] == own.revision && active["policy"] == own.declared
        }))
    }
}

/// Makes the work due that the policy asks for.
pub(super) fn initialize(t: &mut Tx, cfg: &Value) -> Outcome<()> {
    let Some(policy) = Policy::of(cfg)? else {
        return Ok(());
    };
    for (key, wanted) in [(REQUESTS, true), (FILES, policy.files.is_some())] {
        if wanted && t.get(KIND, key)?.is_null() {
            t.put(KIND, key, &json!({"id":key}), Some(t.now))?;
        }
    }
    Ok(())
}

/// One turn. A tenth of the window is soon enough to look again.
pub(super) fn poll(c: &Cluster, policy: &Policy) -> Outcome<bool> {
    let Some(work) = take(c, policy)? else {
        return Ok(false);
    };
    let (done, pause) = if work == REQUESTS {
        (requests(c, policy), policy.window / 10)
    } else {
        let window = policy.files.ok_or("invalid_retention")?;
        (files(c, policy, window), window / 4)
    };
    let more = done == Ok(true);
    let pause = if more { 0 } else { pause.clamp(1000, HOUR) };
    c.db.shared(|t| {
        t.turn(KIND)?;
        t.put(KIND, work, &json!({"id":work}), Some(t.now + pause))
    })?;
    done
}

fn take(c: &Cluster, policy: &Policy) -> Outcome<Option<&'static str>> {
    c.db.shared(|t| {
        t.turn(KIND)?;
        let Some(due) = t.ready(KIND)?.into_iter().next() else {
            return Ok(None);
        };
        let work = match due["id"].as_str() {
            Some(FILES) if policy.files.is_some() => FILES,
            Some(FILES) => {
                t.put(KIND, FILES, &due, None)?;
                return Ok(None);
            }
            _ => REQUESTS,
        };
        // Another Control that takes over from a slow one files the same bytes.
        t.put(KIND, work, &due, Some(t.now + c.ttl))?;
        t.declare_retention(policy.revision, &policy.declared)?;
        Ok(Some(work))
    })
}

/// Says whether there is more to do.
fn requests(c: &Cluster, policy: &Policy) -> Outcome<bool> {
    let (started, turn) = (Instant::now(), Duration::from_millis(c.ttl / 2));
    let found =
        c.db.read(|t| t.aged(t.now.saturating_sub(policy.window), BATCH))?;
    let next = AtomicUsize::new(0);
    let work = || -> Outcome<()> {
        while started.elapsed() <= turn && !lease::leaving() {
            let Some(id) = found.get(next.fetch_add(1, Ordering::Relaxed)) else {
                break;
            };
            if let Err(code) = reduce(c, policy, id) {
                hold(c, policy, id, &code)?;
            }
        }
        Ok(())
    };
    thread::scope(|s| {
        let workers: Vec<_> = (0..SIDE_BY_SIDE).map(|_| s.spawn(work)).collect();
        workers
            .into_iter()
            .try_for_each(|w| w.join().map_err(|_| "job_panicked")?)
    })?;
    let looked = next.load(Ordering::Relaxed).min(found.len());
    Ok(looked < found.len() || looked as i64 == BATCH)
}

/// The request stays whole. Its reason is written down, and it comes again later.
fn hold(c: &Cluster, policy: &Policy, id: &str, code: &str) -> Outcome<()> {
    c.db.shared(|t| {
        t.get("request", id)?;
        let mut entry = t.get("archive", id)?;
        if !entry["sha256"].is_string() || !entry["compacted"].is_null() {
            return Ok(());
        }
        entry["ended_at"] = json!(t.last_event_at(id)?);
        if code == "retained" {
            return t.put("archive", id, &entry, None);
        }
        if entry["held"]["code"] != code {
            let _about = c.about(Some(id));
            journal::failed(Warn, "retention.held", code, json!({}));
            entry["held"] = json!({"code":code,"since":t.now});
        }
        entry["review_at"] = json!(t.now + (policy.window / 10).clamp(1000, HOUR));
        t.put("archive", id, &entry, None)
    })
}

fn reduce(c: &Cluster, policy: &Policy, id: &str) -> Outcome<()> {
    let (held, entry, kept) = c.db.read(|t| {
        let mut held = t.held(id)?;
        let entry = t.get("archive", id)?;
        if held.is_some() {
            return Ok((held, entry, true));
        }
        let kept = t.statement(id)?["record_kept"] == true;
        if kept {
            // The ledger itself says whether everything of the request is over.
            let (ledger, r) = (t.ledger_of(id)?, t.get("request", id)?);
            let over =
                devdesk_core::service_transactions::can_finish(&ledger, id, text(&r, "status")?);
            if !over.map_err(|e| e.code)? {
                held = Some("operation_open".into());
            }
        }
        Ok((held, entry, kept))
    })?;
    match held.as_deref() {
        None => {}
        // Another Control was faster.
        Some("compacted") => return Ok(()),
        // Something was added after the end, so the archive is written once more.
        Some("archive_behind") => {
            return c.db.shared(|t| {
                let r = t.get("request", id)?;
                if t.get("archive", id)? != entry {
                    return Ok(());
                }
                t.put(
                    "archive",
                    id,
                    &json!({"id":id,"through":r["revision"]}),
                    Some(t.now),
                )
            });
        }
        Some(reason) => return Err(reason.into()),
    }
    checked(
        entry["sha256"] == archive::again(c, &entry)?,
        "archive_differs",
    )?;
    read_back(c, &entry)?;
    let records = c.db.read(|t| t.records_of(id))?;
    // Every copy is read back before it counts as published.
    let filed = archive::store(c, id, &records)?;
    let digest = MaterialRef::digest(records.as_bytes());
    c.db.shared(|t| {
        t.turn(KIND)?;
        t.get("request", id)?;
        if kept {
            // Nobody may find a dispute about one of its entries meanwhile.
            t.hold_ledger()?;
        }
        if t.held(id)?.as_deref() == Some("compacted") {
            return Ok(());
        }
        let mut statement = t.statement(id)?;
        checked(
            statement["archive"] == entry["sha256"]
                && statement["records_sha256"] == digest.as_str()
                && statement["record_kept"] == kept,
            "retention_changed",
        )?;
        statement["version"] = json!(1);
        statement["at"] = json!(t.now);
        statement["key"] = policy.declared["public_key"].clone();
        statement["records"] = filed.clone();
        let signed = statement.to_string();
        let signature = policy.seal.sign(&signed);
        t.compact(id, &signed, &signature)
    })
}

/// Every copy of every part is there and is what its digest says, and so is the whole.
fn read_back(c: &Cluster, entry: &Value) -> Outcome<()> {
    let mut whole = archive::Sum::default();
    for part in archive::parts(entry)? {
        let copies = c.copies(part).or_else(|_| {
            // This writes a copy that is missing once more.
            c.read_object(part)?;
            c.copies(part)
                .map_err(|_| String::from("archive_unreadable"))
        })?;
        whole.add(copies.first().ok_or("archive_unreadable")?);
    }
    checked(entry["sha256"] == whole.digest(), "archive_unreadable")
}

/// Says whether there is more to do.
fn files(c: &Cluster, policy: &Policy, window: u64) -> Outcome<bool> {
    let found =
        c.db.read(|t| t.unreferenced(t.now.saturating_sub(window)))?;
    let used: Vec<String> =
        serde_json::from_value(found["referenced"].clone()).map_err(|_| "corrupt_layout")?;
    let orphans = found["orphans"].as_array().ok_or("corrupt_layout")?;
    if !used.is_empty() {
        c.db.shared(|t| {
            t.turn("collect")?;
            t.mark_referenced(&used)
        })?;
    }
    if !orphans.is_empty() {
        let seen = found["cursor"].as_i64().ok_or("corrupt_layout")?;
        // The bytes stay for one more window: a backup of the database may still name them.
        let given_up =
            c.db.write(|t| t.retire_files(&found["orphans"], seen, t.now + window))?;
        if given_up > 0 {
            journal::write(Info, "retention.files_given_up", json!({"count":given_up}));
        }
    }
    let swept = c.db.shared(|t| {
        t.turn("collect")?;
        t.sweep(t.now.saturating_sub(window.max(policy.window)))
    })?;
    Ok(used.len() + orphans.len() >= PAGE || swept as usize >= PAGE)
}
