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

impl Lease {
    /// Append after "run", before the image. The engine alone writes the cidfile.
    pub(crate) fn attach(command: &mut Command, purpose: &'static str) -> Result<Self> {
        let run = uuid::Uuid::new_v4().simple().to_string();
        let (directory, owner, podman) = if command.get_program() == "docker" {
            let directory = std::env::home_dir()
                .ok_or_else(|| err("storage_error", "无法确定 Docker 运行登记目录"))?
                .join(".local/state/devdesk/docker-runs")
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
        if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        if self.podman.is_some() {
            sandbox::remove(id);
            return true;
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
        if check.stdout.trim_ascii()
            != format!("{id} devdesk {} {}", self.run, self.purpose).as_bytes()
        {
            return false;
        }
        capture_split("docker", &["rm".into(), "-f".into(), id.into()], timeout).is_ok_and(|out| {
            out.code == 0 || String::from_utf8_lossy(&out.stderr).contains("No such container")
        })
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let cid = self.directory.join("cid");
        match self.container_id() {
            Ok(value) if self.remove(&value) => {
                let _ = fs::remove_file(cid);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return, // On ambiguity preserve the receipt for manual inspection.
        }
        let _ = fs::remove_file(self.directory.join("owner"));
        let _ = fs::remove_dir(&self.directory);
    }
}
