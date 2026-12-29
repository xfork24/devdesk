//! Temporary Docker runs shared with scripts/domain/docker_resources.py.
//! A killed Host releases the flock but leaves the engine's full ID for inspection.
use super::*;
use crate::{domain_packages::sandbox, process::capture_split};
use std::{
    fs::{DirBuilder, File},
    io::Write,
    os::unix::fs::DirBuilderExt,
    process::Command,
    time::Duration,
};

pub(crate) struct Lease {
    directory: PathBuf,
    _owner: Option<File>,
    podman: Option<tempfile::TempDir>,
    purpose: &'static str,
    run: String,
}

fn registry() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join(".local/state/devdesk/docker-runs"))
}

/// Removes containers whose Host was killed. Losing its input ends a container, unless its
/// handler is in an endless loop. Without a receipt nobody knows the owner, so those stay.
pub(crate) fn sweep(purpose: &str) {
    let Some(registry) = registry() else {
        return;
    };
    let Ok(listed) = sandbox::ask(&[
        "ps",
        "--all",
        "--no-trunc",
        "--filter=label=devdesk.managed-by=devdesk",
        &format!("--filter=label=devdesk.purpose={purpose}"),
        r#"--format={{.ID}} {{.Label "devdesk.run"}}"#,
    ]) else {
        return;
    };
    // An owner holds its lock before its container exists, so a free lock means it is gone.
    for row in String::from_utf8_lossy(&listed.stdout).lines() {
        let Some((id, run)) = row.split_once(' ') else {
            continue;
        };
        if uuid::Uuid::try_parse(run).is_err() {
            continue;
        }
        let directory = registry.join(run);
        let Ok(owner) = File::open(directory.join("owner")) else {
            continue;
        };
        if owner.try_lock().is_ok() && remove(id, run, purpose) {
            eprintln!("container of an ended process removed: {id}");
            forget(&directory);
        }
    }
}

fn forget(directory: &Path) {
    let _ = fs::remove_file(directory.join("cid"));
    let _ = fs::remove_file(directory.join("owner"));
    let _ = fs::remove_dir(directory);
}

/// Removes the container only if its labels still name this run.
fn remove(id: &str, run: &str, purpose: &str) -> bool {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let timeout = Duration::from_secs(5);
    let query = [
        "container".into(), "inspect".into(), "--format".into(),
        r#"{{.Id}} {{index .Config.Labels "devdesk.managed-by"}} {{index .Config.Labels "devdesk.run"}} {{index .Config.Labels "devdesk.purpose"}}"#.into(),
        id.into()
    ];
    let Ok(check) = capture_split("docker", &query, timeout) else {
        return false;
    };
    if check.code != 0 {
        return String::from_utf8_lossy(&check.stderr).contains("No such container");
    }
    if check.stdout.trim_ascii() != format!("{id} devdesk {run} {purpose}").as_bytes() {
        return false;
    }
    capture_split("docker", &["rm".into(), "-f".into(), id.into()], timeout).is_ok_and(|out| {
        out.code == 0 || String::from_utf8_lossy(&out.stderr).contains("No such container")
    })
}

impl Lease {
    /// Append after "run", before the image. The engine alone writes the cidfile.
    pub(crate) fn attach(command: &mut Command, purpose: &'static str) -> Result<Self> {
        let run = uuid::Uuid::new_v4().simple().to_string();
        let (directory, owner, podman) = if command.get_program() == "docker" {
            let directory = registry()
                .ok_or_else(|| err("storage_error", "无法确定 Docker 运行登记目录"))?
                .join(&run);
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&directory)
                .map_err(storage)?;
            let mut file = File::create_new(directory.join("owner")).map_err(storage)?;
            file.lock().map_err(storage)?;
            file.write_all(purpose.as_bytes()).map_err(storage)?;
            command
                .arg("--label=devdesk.managed-by=devdesk")
                .arg(format!("--label=devdesk.run={run}"))
                .arg(format!("--label=devdesk.purpose={purpose}"));
            (directory, Some(file), None)
        } else {
            // Deployed Podman uses the node's own lock, labels and orphan sweeper.
            let temp = tempfile::tempdir().map_err(storage)?;
            (temp.path().to_owned(), None, Some(temp))
        };
        command.arg("--cidfile").arg(directory.join("cid"));
        Ok(Self {
            directory,
            _owner: owner,
            podman,
            purpose,
            run,
        })
    }

    pub(crate) fn container_id(&self) -> std::io::Result<String> {
        fs::read_to_string(self.directory.join("cid")).map(|id| id.trim().to_owned())
    }

    fn remove(&self, id: &str) -> bool {
        if self.podman.is_some() {
            sandbox::remove(id);
            return true;
        }
        remove(id, &self.run, self.purpose)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        match self.container_id() {
            Ok(value) if self.remove(&value) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return, // On ambiguity preserve the receipt for manual inspection.
        }
        forget(&self.directory);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain_packages::worker::IMAGE_REFERENCE;

    /// A handler that never returns, in a container of the run that `command` is labelled with.
    fn endless(mut command: Command) -> String {
        command.args([
            "--detach",
            "--rm",
            "--network=none",
            "--cpus=0.1",
            "--entrypoint=node",
        ]);
        command.args([IMAGE_REFERENCE, "-e", "for(;;);"]);
        let started = command.output().unwrap();
        assert!(started.status.success(), "{started:?}");
        String::from_utf8(started.stdout).unwrap().trim().to_owned()
    }

    fn running(id: &str) -> bool {
        let found = sandbox::ask(&["ps", "--quiet", &format!("--filter=id={id}")]).unwrap();
        !found.stdout.trim_ascii().is_empty()
    }

    /// The receipt of a killed process: the files are there and nobody holds the lock.
    fn abandoned(purpose: &str) -> (PathBuf, String) {
        let run = uuid::Uuid::new_v4().simple().to_string();
        let directory = registry().unwrap().join(&run);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("owner"), purpose).unwrap();
        let mut command = Command::new("docker");
        command.arg("run").arg("--label=devdesk.managed-by=devdesk");
        command.arg(format!("--label=devdesk.run={run}"));
        command.arg(format!("--label=devdesk.purpose={purpose}"));
        command.arg("--cidfile").arg(directory.join("cid"));
        (directory, endless(command))
    }

    #[test]
    #[ignore = "requires the real Docker daemon and the pinned domain worker image"]
    fn an_endless_handler_of_a_killed_host_is_removed_and_nothing_else() {
        let (dead, orphan) = abandoned("worker");
        let (other, unrelated) = abandoned("sandbox-probe");
        let mut command = Command::new("docker");
        command.arg("run");
        let lease = Lease::attach(&mut command, "worker").unwrap();
        let living = endless(command);
        sandbox::sweep();
        let left = [running(&orphan), running(&unrelated), running(&living)];
        for (directory, id) in [(&dead, &orphan), (&other, &unrelated)] {
            sandbox::remove(id);
            forget(directory);
        }
        drop(lease);
        assert_eq!(left, [false, true, true]);
        assert!(!running(&living));
    }
}
