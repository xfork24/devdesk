//! Files that containers mount, named by their content. Docker Desktop keeps handles for every
//! path it was ever given, also after the container is gone, and visits all of them at every
//! start. A new name per container made each start slower than the one before.
use super::*;
use std::{
    fs::{File, Permissions},
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    time::{Duration, SystemTime},
};

/// A file nobody used for this long is removed. A new package version leaves its old ones behind.
pub(super) const UNUSED: Duration = Duration::from_secs(24 * 60 * 60);
/// Another process may remove or repair the file between two of our steps.
const ATTEMPTS: usize = 16;

/// The file stays as long as somebody holds it.
#[derive(Debug)]
pub(crate) struct SharedFile {
    path: PathBuf,
    _held: File,
}

impl SharedFile {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

pub(super) fn share(directory: &Path, body: &[u8]) -> Result<SharedFile> {
    let path = directory.join(format!("{:x}.mjs", Sha256::digest(body)));
    for _ in 0..ATTEMPTS {
        match File::open(&path) {
            Ok(file) => {
                file.lock_shared().map_err(storage)?;
                if !names(&path, &file) {
                    continue;
                }
                if fs::read(&path).map_err(storage)? == body {
                    file.set_modified(SystemTime::now()).map_err(storage)?;
                    return Ok(SharedFile { path, _held: file });
                }
                // Cut short by a full disk, or changed by hand.
                fs::remove_file(&path).map_err(storage)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                publish(directory, &path, body)?;
            }
            Err(error) => return Err(storage(error)),
        }
    }
    Err(err("storage_error", "处理器文件一直被其他进程改动"))
}

/// Whether the path still leads to the file that was opened.
fn names(path: &Path, file: &File) -> bool {
    let inode = |meta: fs::Metadata| (meta.dev(), meta.ino());
    match (fs::symlink_metadata(path), file.metadata()) {
        (Ok(found), Ok(held)) => inode(found) == inode(held),
        _ => false,
    }
}

fn publish(directory: &Path, path: &Path, body: &[u8]) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(directory).map_err(storage)?;
    file.write_all(body).map_err(storage)?;
    // Readable for the user inside the container, who is nobody we know.
    file.as_file()
        .set_permissions(Permissions::from_mode(0o444))
        .map_err(storage)?;
    match file.persist_noclobber(path) {
        Err(error) if error.error.kind() != std::io::ErrorKind::AlreadyExists => {
            Err(storage(error.error))
        }
        _ => Ok(()),
    }
}

/// Removes what nobody holds and nobody used for `age`.
pub(super) fn forget(directory: &Path, age: Duration) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if !path.extension().is_some_and(|kind| kind == "mjs") {
            continue;
        }
        let Ok(file) = File::open(&path) else {
            continue;
        };
        let unused = file
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|used| used.elapsed().is_ok_and(|passed| passed >= age));
        if unused && file.try_lock().is_ok() && names(&path, &file) {
            let _ = fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containers_of_one_handler_share_one_path() {
        let place = tempfile::tempdir().unwrap();
        let first = share(place.path(), b"export const handlers = {};").unwrap();
        let second = share(place.path(), b"export const handlers = {};").unwrap();
        let other = share(place.path(), b"another module").unwrap();
        assert_eq!(first.path(), second.path());
        assert_ne!(first.path(), other.path());
        assert_eq!(fs::read_dir(place.path()).unwrap().count(), 2);
        assert_eq!(fs::metadata(first.path()).unwrap().mode() & 0o777, 0o444);
    }

    #[test]
    fn a_damaged_file_is_written_again() {
        let place = tempfile::tempdir().unwrap();
        let path = share(place.path(), b"whole").unwrap().path().to_owned();
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"wh").unwrap();
        let repaired = share(place.path(), b"whole").unwrap();
        assert_eq!(fs::read(repaired.path()).unwrap(), b"whole");
    }

    #[test]
    fn only_files_that_nobody_uses_are_forgotten() {
        let place = tempfile::tempdir().unwrap();
        let held = share(place.path(), b"held").unwrap();
        let left = share(place.path(), b"left").unwrap().path().to_owned();
        forget(place.path(), Duration::from_secs(60));
        assert!(left.exists());
        // A process that another test just forked holds a copy of the lock for a moment.
        for _ in 0..100 {
            forget(place.path(), Duration::ZERO);
            if !left.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(held.path().exists() && !left.exists());
        // The next user simply writes it again.
        assert!(share(place.path(), b"left").unwrap().path().exists());
    }

    #[test]
    fn users_and_a_sweep_at_the_same_time_never_lose_a_file() {
        let place = tempfile::tempdir().unwrap();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..50 {
                        let file = share(place.path(), b"contended").unwrap();
                        assert_eq!(fs::read(file.path()).unwrap(), b"contended");
                    }
                });
            }
            scope.spawn(|| {
                for _ in 0..50 {
                    forget(place.path(), Duration::ZERO);
                }
            });
        });
    }
}
