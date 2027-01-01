//! Bodies this process has already checked against their digest.
//!
//! Scheduling reads the same step bodies after every commit. A body is named by its digest and
//! its file never changes, so reading and hashing it once is enough for as long as the file on
//! disk is still the one that was checked.
use super::*;
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::MetadataExt,
    sync::{Arc, Mutex, OnceLock},
};

/// Shared by all projects of the process. It only bounds memory; a miss reads the file again.
const KEPT_BYTES: usize = 64 * 1024 * 1024;
const KEPT_BODY: usize = KEPT_BYTES / 2;

/// What tells the checked file from one that was replaced or changed since.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    length: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

struct Body {
    stamp: Stamp,
    bytes: Arc<[u8]>,
    used: u64,
}

#[derive(Default)]
struct Bodies {
    held: HashMap<(PathBuf, String), Body>,
    bytes: usize,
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
    // Taken before the read: a file replaced during it no longer matches on the next one.
    let Some(stamp) = stamp(source) else {
        return load();
    };
    let bodies = BODIES.get_or_init(Default::default);
    let key = (source.to_owned(), sha256.to_owned());
    let held = bodies.lock().map_err(storage)?.find(&key, stamp);
    if let Some(bytes) = held {
        return Ok(Some(bytes.to_vec()));
    }
    let bytes = load()?;
    if let Some(bytes) = bytes.as_ref().filter(|bytes| bytes.len() <= KEPT_BODY) {
        bodies
            .lock()
            .map_err(storage)?
            .keep(key, stamp, bytes.as_slice().into());
    }
    Ok(bytes)
}

impl Bodies {
    fn find(&mut self, key: &(PathBuf, String), stamp: Stamp) -> Option<Arc<[u8]>> {
        self.clock += 1;
        let clock = self.clock;
        let body = self.held.get_mut(key).filter(|body| body.stamp == stamp)?;
        body.used = clock;
        Some(body.bytes.clone())
    }

    fn keep(&mut self, key: (PathBuf, String), stamp: Stamp, bytes: Arc<[u8]>) {
        self.bytes += bytes.len();
        let used = self.clock;
        if let Some(replaced) = self.held.insert(key, Body { stamp, bytes, used }) {
            self.bytes -= replaced.bytes.len();
        }
        while self.bytes > KEPT_BYTES {
            let Some(oldest) = self
                .held
                .iter()
                .min_by_key(|(_, body)| body.used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };
            if let Some(dropped) = self.held.remove(&oldest) {
                self.bytes -= dropped.bytes.len();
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
        for n in 0..most {
            bodies.keep(key(n), stamp, vec![0; KEPT_BODY].into());
            bodies.find(&key(n), stamp).unwrap();
        }
        bodies.find(&key(0), stamp).unwrap();
        bodies.keep(key(most), stamp, vec![0; KEPT_BODY].into());
        assert!(bodies.find(&key(0), stamp).is_some());
        assert!(bodies.find(&key(1), stamp).is_none());
        assert_eq!(bodies.bytes, KEPT_BYTES);
    }
}
