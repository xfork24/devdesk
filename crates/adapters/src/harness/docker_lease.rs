//! Temporary Docker runs shared with scripts/domain/docker_resources.py. A receipt lasts until its
//! container is known to be gone. Whoever sweeps next settles what a killed Host, a killed client
//! or a busy engine left behind.
use super::*;
use crate::{
    domain_packages::sandbox,
    process::{self, capture_split},
};
use std::{
    collections::BTreeMap,
    fs::{DirBuilder, File},
    io::Write,
    os::unix::fs::DirBuilderExt,
    process::Command,
    time::Duration,
};

/// What the platform starts by itself. The runs of drill scripts have other purposes and may hold
/// volumes, so a person removes those.
const PURPOSES: [&str; 9] = [
    "worker",
    "agent",
    "claude-login",
    "claude-models",
    "model-catalog",
    "protocol-probe",
    "mount-preflight",
    "mount-refresh",
    "scratch-tools",
];
/// A client that was just killed may still have a creation under way in the engine.
const SETTLED: Duration = Duration::from_secs(120);

pub(crate) struct Lease {
    directory: PathBuf,
    _owner: Option<File>,
    podman: Option<tempfile::TempDir>,
    purpose: &'static str,
    run: String,
    ended: bool,
}

fn registry() -> Option<PathBuf> {
    Some(std::env::home_dir()?.join(".local/state/devdesk/docker-runs"))
}

/// Settles the receipts of ended processes and of containers that could not be removed at once.
pub(crate) fn sweep() {
    sweep_older(SETTLED);
}

fn sweep_older(age: Duration) {
    let Some(registry) = registry() else {
        return;
    };
    let listed = || {
        let found = sandbox::ask(&[
            "ps",
            "--all",
            "--no-trunc",
            "--filter=label=devdesk.managed-by=devdesk",
            r#"--format={{.Label "devdesk.run"}} {{.ID}}"#,
        ])
        .ok()
        .filter(|found| found.code == 0)?;
        let mut containers = BTreeMap::<String, Vec<String>>::new();
        for row in String::from_utf8_lossy(&found.stdout).lines() {
            if let Some((run, id)) = row.split_once(' ') {
                containers.entry(run.into()).or_default().push(id.into());
            }
        }
        Some(containers)
    };
    settle(&registry, age, listed, |id, run, purpose| {
        let removed = remove(id, run, purpose);
        if removed {
            eprintln!("container of an ended run removed: {id}");
        }
        removed
    });
}

/// The runs that ended are found before the containers are listed, so none can appear afterwards.
fn settle(
    registry: &Path,
    age: Duration,
    listed: impl FnOnce() -> Option<BTreeMap<String, Vec<String>>>,
    remove: impl Fn(&str, &str, &str) -> bool,
) {
    let ended: Vec<_> = fs::read_dir(registry)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let run = entry.file_name().into_string().ok()?;
            uuid::Uuid::try_parse(&run).ok()?;
            let old = entry.metadata().and_then(|meta| meta.modified()).ok()?;
            let purpose = ended(&entry.path())?;
            (old.elapsed().ok()? >= age).then_some((entry.path(), run, purpose))
        })
        .collect();
    if ended.is_empty() {
        return;
    }
    let Some(containers) = listed() else {
        return;
    };
    for (directory, run, purpose) in ended {
        let left = containers.get(&run).map(Vec::as_slice).unwrap_or_default();
        if left.iter().all(|id| remove(id, &run, &purpose)) {
            forget(&directory);
        }
    }
}

/// The purpose of a run of ours whose owner is gone. An owner holds its lock before its container
/// exists, so a free lock means that it is gone.
fn ended(directory: &Path) -> Option<String> {
    let owner = match File::open(directory.join("owner")) {
        Ok(owner) => owner,
        // Killed before it wrote its name.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Some(String::new()),
        Err(_) => return None,
    };
    owner.try_lock().ok()?;
    let purpose = fs::read_to_string(directory.join("owner")).ok()?;
    (purpose.is_empty() || PURPOSES.contains(&purpose.as_str())).then_some(purpose)
}

fn forget(directory: &Path) {
    let _ = fs::remove_file(directory.join("cid"));
    let _ = fs::remove_file(directory.join("owner"));
    let _ = fs::remove_dir(directory);
}

/// Runs a short container to its end. If it is cut off, the container goes with the lease.
pub(crate) fn run(
    purpose: &'static str,
    args: &[String],
    timeout: Duration,
) -> Result<process::Output> {
    let mut command = Command::new("docker");
    command.args(["run", "--rm"]);
    let mut lease = Lease::attach(&mut command, purpose)?;
    command.args(args);
    let output = process::capture_command_split(command, timeout, None)?;
    lease.ended();
    Ok(output)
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
        debug_assert!(
            PURPOSES.contains(&purpose),
            "{purpose} would never be swept"
        );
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
            let temp = sandbox::scratch().map_err(storage)?;
            (temp.path().to_owned(), None, Some(temp))
        };
        command.arg("--cidfile").arg(directory.join("cid"));
        Ok(Self {
            directory,
            _owner: owner,
            podman,
            purpose,
            run,
            ended: false,
        })
    }

    pub(crate) fn container_id(&self) -> std::io::Result<String> {
        fs::read_to_string(self.directory.join("cid")).map(|id| id.trim().to_owned())
    }

    /// The client of a `--rm` run came to its own end. It waits for the removal before that.
    pub(crate) fn ended(&mut self) {
        self.ended = true;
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
        // Without an ID the client was killed early, and the engine may still be creating the
        // container. The receipt then waits for the next sweep, like one of a failed removal.
        if self.ended || self.container_id().is_ok_and(|id| self.remove(&id)) {
            forget(&self.directory);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain_packages::worker::IMAGE_REFERENCE;
    use std::collections::BTreeSet;

    /// They sweep the same registry, so only one of them runs at a time.
    static ENGINE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A process that another test just forked holds copies of our locks until it runs its program.
    /// A sweep then takes the owner for alive and comes again later.
    fn soon(mut done: impl FnMut() -> bool) {
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(std::time::Instant::now() < until, "it never came true");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn receipt(registry: &Path, purpose: &str) -> (PathBuf, String) {
        let run = uuid::Uuid::new_v4().simple().to_string();
        let directory = registry.join(&run);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("owner"), purpose).unwrap();
        fs::write(directory.join("cid"), "id").unwrap();
        (directory, run)
    }

    #[test]
    fn a_receipt_goes_when_its_container_is_gone_and_not_before() {
        let place = tempfile::tempdir().unwrap();
        let (finished, _) = receipt(place.path(), "worker");
        let (running, run) = receipt(place.path(), "agent");
        let (stuck, other) = receipt(place.path(), "protocol-probe");
        let (drill, _) = receipt(place.path(), "postgres");
        let (living, _) = receipt(place.path(), "worker");
        let owner = File::open(living.join("owner")).unwrap();
        owner.lock().unwrap();
        let removed = std::cell::RefCell::new(vec![]);
        let listed = || {
            Some(BTreeMap::from([
                (run.clone(), vec!["one".into()]),
                (other.clone(), vec!["two".into()]),
            ]))
        };
        let remove = |id: &str, _: &str, purpose: &str| {
            removed.borrow_mut().push(format!("{purpose} {id}"));
            id == "one"
        };
        settle(place.path(), SETTLED, listed, remove);
        assert!(removed.borrow().is_empty() && finished.exists());
        settle(place.path(), Duration::ZERO, || None, remove);
        assert!(
            finished.exists(),
            "nothing is known while the engine is away"
        );
        soon(|| {
            settle(place.path(), Duration::ZERO, listed, remove);
            !finished.exists() && !running.exists()
        });
        let asked = |name: &str| removed.borrow().iter().any(|found| found == name);
        soon(|| {
            settle(place.path(), Duration::ZERO, listed, remove);
            asked("protocol-probe two")
        });
        assert!(asked("agent one"));
        assert_eq!(removed.borrow().iter().collect::<BTreeSet<_>>().len(), 2);
        let left = [&finished, &running, &stuck, &drill, &living].map(|d| d.exists());
        assert_eq!(left, [false, false, true, true, true]);
    }

    #[test]
    fn a_client_killed_before_it_knew_its_container_leaves_a_receipt() {
        let mut command = Command::new("docker");
        let lease = Lease::attach(&mut command, "worker").unwrap();
        let directory = lease.directory.clone();
        assert_eq!(ended(&directory), None);
        drop(lease);
        soon(|| ended(&directory).as_deref() == Some("worker"));
        forget(&directory);

        let mut lease = Lease::attach(&mut command, "worker").unwrap();
        let directory = lease.directory.clone();
        lease.ended();
        drop(lease);
        assert!(!directory.exists());
    }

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

    /// A Host gives up a worker that starts too slowly. Its client may be gone before the
    /// container is there, or before it runs, and `--rm` helps only one that did run.
    #[test]
    #[ignore = "requires the real Docker daemon and the pinned domain worker image"]
    fn a_client_killed_at_any_moment_of_the_start_leaves_no_container() {
        let _engine = ENGINE.lock().unwrap_or_else(|p| p.into_inner());
        let mut runs = vec![];
        for wait in [0, 40, 80, 120, 200, 400, 800] {
            let mut command = Command::new("docker");
            command.args(["run", "--rm", "-i", "--network=none"]);
            let lease = Lease::attach(&mut command, "worker").unwrap();
            command.args(["--entrypoint=node", IMAGE_REFERENCE, "-e", "for(;;);"]);
            let mut client = command.spawn().unwrap();
            std::thread::sleep(Duration::from_millis(wait));
            client.kill().unwrap();
            client.wait().unwrap();
            runs.push(lease.run.clone());
        }
        std::thread::sleep(Duration::from_secs(5));
        for run in runs {
            soon(|| {
                sweep_older(Duration::from_secs(4));
                !registry().unwrap().join(&run).exists()
            });
            let filter = format!("--filter=label=devdesk.run={run}");
            let left = sandbox::ask(&["ps", "--all", "--quiet", &filter]).unwrap();
            assert!(left.stdout.trim_ascii().is_empty(), "{run}");
        }
    }

    #[test]
    #[ignore = "requires the real Docker daemon and the pinned domain worker image"]
    fn an_endless_handler_of_a_killed_host_is_removed_and_nothing_else() {
        let _engine = ENGINE.lock().unwrap_or_else(|p| p.into_inner());
        let (dead, orphan) = abandoned("worker");
        let (other, unrelated) = abandoned("sandbox-probe");
        let old = std::time::SystemTime::now() - SETTLED;
        File::open(&dead).unwrap().set_modified(old).unwrap();
        let mut command = Command::new("docker");
        command.arg("run");
        let lease = Lease::attach(&mut command, "worker").unwrap();
        let living = endless(command);
        sweep();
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
