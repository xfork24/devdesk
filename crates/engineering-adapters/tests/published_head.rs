//! The read-only core of cross-root reuse: is a merged revision still on the remote mainline?
use devdesk_core::id;
use devdesk_engineering_adapters::CliGit;
use std::{fs, path::Path, process::Command};

fn git(path: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@localhost",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-C",
        ])
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().into()
}

struct Daemon(std::process::Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn serve(base: &Path) -> (Daemon, u16) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let daemon = Daemon(
        Command::new("git")
            .args([
                "daemon",
                "--reuseaddr",
                "--export-all",
                "--listen=127.0.0.1",
                &format!("--port={port}"),
                &format!("--base-path={}", base.display()),
            ])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    (daemon, port)
}

fn commit(repo: &Path, name: &str) -> String {
    fs::write(repo.join(name), name).unwrap();
    git(repo, &["add", "."]);
    git(repo, &["commit", "-m", name]);
    git(repo, &["rev-parse", "HEAD"])
}

#[test]
fn a_merged_revision_is_contained_only_while_the_remote_head_still_has_it() {
    let directory = tempfile::tempdir().unwrap();
    let remotes = directory.path().join("remotes");
    let origin = remotes.join("origin.git");
    fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "--bare", "-b", "main"]);
    let project = id();
    let repo = directory
        .path()
        .join("projects")
        .join(&project)
        .join("repository");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    let (_daemon, port) = serve(&remotes);
    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            &format!("git://127.0.0.1:{port}/origin.git"),
        ],
    );
    let merged = commit(&repo, "merged.txt");
    git(&repo, &["push", origin.to_str().unwrap(), "main"]);
    let adapter = CliGit::new(directory.path()).unwrap();

    let (head, relation) = adapter
        .published_head_contains(&project, "main", &merged)
        .unwrap();
    assert_eq!((head.as_str(), relation), (merged.as_str(), "identical"));

    // The remote moved on: the merged revision is an ancestor of the new head.
    let later = commit(&repo, "later.txt");
    git(&repo, &["push", origin.to_str().unwrap(), "main"]);
    let (head, relation) = adapter
        .published_head_contains(&project, "main", &merged)
        .unwrap();
    assert_eq!((head.as_str(), relation), (later.as_str(), "ancestor"));

    // A revision that was never published diverges from the head.
    git(&repo, &["checkout", "-q", "-b", "side", &merged]);
    let stray = commit(&repo, "stray.txt");
    let (_, relation) = adapter
        .published_head_contains(&project, "main", &stray)
        .unwrap();
    assert_eq!(relation, "diverged");

    // A head this copy never fetched cannot be compared and is not reported as containing.
    let other = directory.path().join("other");
    git(
        directory.path(),
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    let ahead = commit(&other, "ahead.txt");
    git(&other, &["push", origin.to_str().unwrap(), "HEAD:main"]);
    let (head, relation) = adapter
        .published_head_contains(&project, "main", &merged)
        .unwrap();
    assert_eq!((head.as_str(), relation), (ahead.as_str(), "unknown_head"));
}
