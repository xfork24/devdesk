"""Open the local DevDesk workbench on a disposable copy of a stopped trial."""

import argparse
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

from service_lifecycle_live import ROOT, trial_root


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engineering-root", type=Path, required=True)
    parser.add_argument("--web", type=Path, required=True)
    parser.add_argument("--port", type=int, default=56803)
    args = parser.parse_args()
    host = trial_root(args.engineering_root) / "host"
    data = host / "data"
    log = host / "host.log"
    if (
        (host / "ready.json").exists()
        or not log.is_file()
        or '"event":"runtime_stopped"' not in log.read_text()
    ):
        raise ValueError("Stop the trial and wait for Host cleanup first")
    if not (args.web / "index.html").is_file() or any(
        p.is_symlink() for p in data.rglob("*")
    ):
        raise ValueError("Expected a Web bundle and an isolated trial without symlinks")
    with tempfile.TemporaryDirectory(prefix="devdesk-view-") as tmp:
        copy = Path(tmp)
        shutil.copytree(
            data,
            copy / "data",
            ignore=shutil.ignore_patterns(
                "credentials", "*.pem", "*.token", ".devdesk.lock", "*.env", "*-shm"
            ),
        )
        (copy / ".workflow-snapshot-copy").touch()
        env = {
            **os.environ,
            "DEVDESK_VIEW_COPY": tmp,
            "DEVDESK_VIEW_WEB": str(args.web.resolve()),
            "DEVDESK_VIEW_PORT": str(args.port),
        }
        env.pop("DEVDESK_PEER_LINK", None)
        print("Stop with Ctrl+C or touch", copy / "stop", flush=True)
        subprocess.run(
            [
                "cargo",
                "test",
                "--locked",
                "-p",
                "devdesk-host",
                "--bin",
                "devdesk-host",
                "--",
                "--exact",
                "workflow_snapshot::serve_workflow_snapshot",
                "--ignored",
                "--nocapture",
            ],
            cwd=ROOT,
            env=env,
            check=True,
        )


if __name__ == "__main__":
    os.umask(0o077)
    main()
