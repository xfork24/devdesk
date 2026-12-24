//! A loopback Git server for tests that need a `git://` remote; it stops when dropped.
use std::{
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

pub struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `git daemon` only wraps this program: killing the wrapper leaves the server running as an orphan.
fn program() -> PathBuf {
    let output = Command::new("git").arg("--exec-path").output().unwrap();
    assert!(output.status.success(), "git --exec-path failed");
    Path::new(String::from_utf8(output.stdout).unwrap().trim()).join("git-daemon")
}

/// Serves every repository below `base` and returns the port it listens on.
pub fn serve(base: &Path) -> (Daemon, u16) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let daemon = Daemon(
        Command::new(program())
            .args([
                "--reuseaddr",
                "--export-all",
                "--listen=127.0.0.1",
                &format!("--port={port}"),
                &format!("--base-path={}", base.display()),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    (daemon, port)
}
