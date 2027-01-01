//! Bodies this process has already checked against their digest.
//!
//! Scheduling reads the same step bodies after every commit. A body is named by its digest and
//! its file never changes, so reading, hashing and parsing it once is enough for as long as the
//! file on disk is still the one that was checked.
use super::*;
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::MetadataExt,
    sync::{Arc, Mutex, OnceLock},
};

/// Shared by all projects of the process. It only bounds memory; a miss reads the file again.
/// The open workflows of one large change held 62 MB. Less than all of them keeps nothing: each
/// pass reads them in the same order and drops the next one it needs.
const KEPT_BYTES: usize = 128 * 1024 * 1024;
const KEPT_BODY: usize = KEPT_BYTES / 4;

/// What tells the checked file from one that was replaced or changed since.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

/// Text is kept as it was read, a JSON body only as the value it stands for.
#[derive(Clone)]
enum Content {
    Text(Arc<[u8]>),
    Json(Arc<Value>),
}
impl Content {
    fn size(&self) -> usize {
        match self {
            Self::Text(bytes) => bytes.len(),
            Self::Json(value) => held(value),
        }
    }
}

/// About what a value takes in memory: a body of many small fields takes far more than its text.
fn held(value: &Value) -> usize {
    size_of::<Value>()
        + match value {
            Value::String(text) => text.len(),
            Value::Array(items) => items.iter().map(held).sum(),
            Value::Object(fields) => fields
                .iter()
                .map(|(name, field)| 2 * size_of::<String>() + name.len() + held(field))
                .sum(),
            _ => 0,
        }
}

struct Body {
    stamp: Stamp,
    content: Content,
    size: usize,
    used: u64,
}

#[derive(Default)]
struct Bodies {
    held: HashMap<(PathBuf, String), Body>,
    size: usize,
    clock: u64,
}

static BODIES: OnceLock<Mutex<Bodies>> = OnceLock::new();

fn stamp(path: &Path) -> Option<Stamp> {
    let file = fs::symlink_metadata(path)
        .ok()
        .filter(fs::Metadata::is_file)?;
    Some(Stamp {
        device: file.dev(),
        inode: file.ino(),
        length: file.len(),
        modified: (file.mtime(), file.mtime_nsec()),
        changed: (file.ctime(), file.ctime_nsec()),
    })
}

/// `load` reads the body from `source` and checks its digest.
pub(super) fn checked(
    source: &Path,
    sha256: &str,
    load: impl FnOnce() -> Result<Option<Vec<u8>>>,
) -> Result<Option<Vec<u8>>> {
    once(
        source,
        sha256,
        load,
        |content| match content {
            Content::Text(bytes) => Some(Some(bytes.to_vec())),
            Content::Json(_) => None,
        },
        |bytes| {
            let bytes = bytes.as_ref().filter(|bytes| bytes.len() <= KEPT_BODY)?;
            Some(Content::Text(bytes.as_slice().into()))
        },
    )
}

/// The same for a body that is JSON, which `load` also parses. Readers share the value.
pub(super) fn decoded(
    source: &Path,
    sha256: &str,
    load: impl FnOnce() -> Result<Value>,
) -> Result<Arc<Value>> {
    once(
        source,
        sha256,
        || load().map(Arc::new),
        |content| match content {
            Content::Json(value) => Some(value),
            Content::Text(_) => None,
        },
        |value| Some(Content::Json(value.clone())),
    )
}

fn once<T>(
    source: &Path,
    sha256: &str,
    load: impl FnOnce() -> Result<T>,
    open: impl FnOnce(Content) -> Option<T>,
    keep: impl FnOnce(&T) -> Option<Content>,
) -> Result<T> {
    // Taken before the read: a file replaced during it no longer matches on the next one.
    let Some(stamp) = stamp(source) else {
        return load();
    };
    let bodies = BODIES.get_or_init(Default::default);
    let key = (source.to_owned(), sha256.to_owned());
    let found = bodies.lock().map_err(storage)?.find(&key, stamp);
    if let Some(body) = found.and_then(open) {
        return Ok(body);
    }
    let body = load()?;
    if let Some(content) = keep(&body) {
        let size = content.size();
        if size <= KEPT_BODY {
            bodies
                .lock()
                .map_err(storage)?
                .keep(key, stamp, content, size);
        }
    }
    Ok(body)
}

impl Bodies {
    fn find(&mut self, key: &(PathBuf, String), stamp: Stamp) -> Option<Content> {
        self.clock += 1;
        let clock = self.clock;
        let body = self.held.get_mut(key).filter(|body| body.stamp == stamp)?;
        body.used = clock;
        Some(body.content.clone())
    }

    fn keep(&mut self, key: (PathBuf, String), stamp: Stamp, content: Content, size: usize) {
        self.size += size;
        let used = self.clock;
        let body = Body {
            stamp,
            content,
            size,
            used,
        };
        if let Some(replaced) = self.held.insert(key, body) {
            self.size -= replaced.size;
        }
        while self.size > KEPT_BYTES {
            let Some(oldest) = self
                .held
                .iter()
                .min_by_key(|(_, body)| body.used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(dropped) = self.held.remove(&oldest) {
                self.size -= dropped.size;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_body_is_loaded_once_until_its_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("body");
        fs::write(&source, b"first").unwrap();
        let loads = Cell::new(0);
        let read = || {
            checked(&source, "sha", || {
                loads.set(loads.get() + 1);
                fs::read(&source).map(Some).map_err(storage)
            })
            .unwrap()
            .unwrap()
        };
        assert_eq!((read(), read()), (b"first".to_vec(), b"first".to_vec()));
        assert_eq!(loads.get(), 1);
        // Another length: two writes can share one tick of a coarse file system clock.
        fs::write(&source, b"replaced").unwrap();
        assert_eq!(read(), b"replaced");
        assert_eq!(loads.get(), 2);
    }

    /// The inputs of a review or an implementation carry the whole change: 11 to 13 MB so far.
    /// They belong to the running step, which scheduling reads after every commit.
    #[test]
    fn the_inputs_of_a_step_with_a_large_change_are_loaded_once() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("body");
        fs::write(&source, vec![b'x'; 14 * 1024 * 1024]).unwrap();
        let loads = Cell::new(0);
        for _ in 0..3 {
            checked(&source, "sha", || {
                loads.set(loads.get() + 1);
                fs::read(&source).map(Some).map_err(storage)
            })
            .unwrap();
        }
        assert_eq!(loads.get(), 1);
    }

    /// Every field costs memory of its own, so the text alone would not bound it.
    #[test]
    fn a_body_of_many_small_fields_counts_as_what_it_takes_in_memory() {
        let value = json!(vec![json!({"a": 1}); 1_000]);
        let text = value.to_string().len();
        assert!(held(&value) > 5 * text, "{} for {text}", held(&value));
    }

    #[test]
    fn a_body_that_fails_its_check_is_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("body");
        fs::write(&source, b"bad").unwrap();
        assert!(checked(&source, "sha", || Err(err("storage", "摘要不符"))).is_err());
        assert!(
            checked(&source, "sha", || Ok(None)).unwrap().is_none(),
            "the failed read must not have left anything to find"
        );
    }

    #[test]
    fn the_least_recently_used_body_leaves_when_the_bound_is_reached() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("body"), b"x").unwrap();
        let stamp = stamp(&dir.path().join("body")).unwrap();
        let key = |n: usize| (PathBuf::from(n.to_string()), "sha".to_owned());
        let mut bodies = Bodies::default();
        let most = KEPT_BYTES / KEPT_BODY;
        let body = Content::Json(json!("x".repeat(KEPT_BODY - size_of::<Value>())).into());
        assert_eq!(body.size(), KEPT_BODY);
        for n in 0..most {
            bodies.keep(key(n), stamp, body.clone(), body.size());
            bodies.find(&key(n), stamp).unwrap();
        }
        bodies.find(&key(0), stamp).unwrap();
        bodies.keep(key(most), stamp, body.clone(), body.size());
        assert!(bodies.find(&key(0), stamp).is_some());
        assert!(bodies.find(&key(1), stamp).is_none());
        assert_eq!(bodies.size, KEPT_BYTES);
    }
}
