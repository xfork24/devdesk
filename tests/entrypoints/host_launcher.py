#!/usr/bin/env python3
"""Exercise launcher ownership/signals with a disposable worker, never a dataset."""
import json
import os
import pty
from pathlib import Path
import runpy
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

LAUNCHER = Path(__file__).resolve().parents[2] / "scripts/dev/run-host.py"
WRAPPER = """
from pathlib import Path
import runpy, subprocess, sys
from unittest.mock import patch
launcher, home, worker, *arguments = sys.argv[1:]
sys.argv = [launcher, worker, *arguments]
with patch('pathlib.Path.home', return_value=Path(home)), patch('subprocess.run', return_value=subprocess.CompletedProcess([], 0)):
    runpy.run_path(launcher, run_name='__main__')
"""


class TrialWorkbench(unittest.TestCase):
    def test_discover_only_for_server_and_keep_explicit_configuration(self):
        configure = runpy.run_path(str(LAUNCHER))["configure_trial_workbench"]
        with patch.dict(os.environ, {}, clear=True), \
                patch("pathlib.Path.is_file", return_value=True), \
                patch("subprocess.run", return_value=subprocess.CompletedProcess(
                    [], 0, stdout=sys.executable + "\n")) as run:
            configure(["--setup"])
            run.assert_not_called()
            configure(["--port", "4317"])
            self.assertEqual(os.environ["DEVDESK_TRIAL_BROWSER_BIN"], sys.executable)
            self.assertTrue(Path(os.environ["DEVDESK_TRIAL_WEB_ROOT"]).is_absolute())
            configure(["--port", "4317"])
            run.assert_called_once()

    def test_missing_browser_never_claims_browser_verification(self):
        configure = runpy.run_path(str(LAUNCHER))["configure_trial_workbench"]
        with patch.dict(os.environ, {}, clear=True), patch("pathlib.Path.is_file", return_value=True), \
                patch("subprocess.run", side_effect=FileNotFoundError()):
            configure(["--port", "4317"])
            self.assertNotIn("DEVDESK_TRIAL_WEB_ROOT", os.environ)
            self.assertNotIn("DEVDESK_TRIAL_BROWSER_BIN", os.environ)


@unittest.skipUnless(sys.platform == "darwin", "macOS launcher owns the signed child")
class LauncherLifecycle(unittest.TestCase):
    def test_detached_launcher_records_and_forwards_termination(self):
        # Only code-signature validation is replaced. Popen, signal forwarding,
        # process ownership and waits run through production code in a private home.
        for signum in (signal.SIGTERM, signal.SIGHUP):
            with self.subTest(signal=signum.name), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                worker = root / "worker"
                worker.write_text(
                    "#!" + sys.executable + "\n"
                    "import time\n"
                    "print('fixture-worker-ready', flush=True)\n"
                    "time.sleep(30)\n"
                )
                worker.chmod(0o700)
                output = root / "launcher.log"
                with output.open("w") as log:
                    process = subprocess.Popen(
                        [sys.executable, "-c", WRAPPER, str(LAUNCHER), str(root), str(worker),
                         "--data", str(root / "data")],
                        stdin=subprocess.DEVNULL,
                        stdout=log,
                        stderr=subprocess.STDOUT,
                        start_new_session=True,
                    )
                    try:
                        deadline = time.monotonic() + 5
                        while "fixture-worker-ready" not in output.read_text():
                            self.assertIsNone(process.poll(), output.read_text())
                            self.assertLess(time.monotonic(), deadline, output.read_text())
                            time.sleep(0.01)
                        process.send_signal(signum)
                        self.assertEqual(process.wait(timeout=5), 128 + signum)
                    finally:
                        if process.poll() is None:
                            os.killpg(process.pid, signal.SIGKILL)
                            process.wait(timeout=5)
                events = [json.loads(line) for line in output.read_text().splitlines() if line.startswith("{")]
                self.assertEqual([event["event"] for event in events], ["started", "signal_received", "exited"])
                start, received, exit_event = events
                self.assertEqual(start["process_group"], process.pid)
                self.assertEqual(start["session_id"], process.pid)
                self.assertEqual(received["signal"], signum.name)
                self.assertEqual(exit_event["returncode"], -signum)
                self.assertEqual(exit_event["host_pid"], start["host_pid"])
                with self.assertRaises(ProcessLookupError):
                    os.kill(start["host_pid"], 0)

    def at_terminal(self, root, body):
        """Starts a serving worker whose output is a terminal, and returns what it shows."""
        worker = root / "worker"
        worker.write_text("#!" + sys.executable + "\nimport sys\n" + body)
        worker.chmod(0o700)
        shown, terminal = pty.openpty()
        process = subprocess.Popen(
            [sys.executable, "-c", WRAPPER, str(LAUNCHER), str(root), str(worker),
             "--data", str(root / "data"), "--port", "4317"],
            stdin=subprocess.DEVNULL, stdout=terminal, stderr=terminal, start_new_session=True,
            env={**os.environ, "DEVDESK_TRIAL_WEB_ROOT": "x", "DEVDESK_TRIAL_BROWSER_BIN": "x"},
        )
        os.close(terminal)
        text = b""
        try:
            while chunk := os.read(shown, 4096):
                text += chunk
        except OSError:
            pass  # The terminal is gone once everyone has closed it.
        finally:
            os.close(shown)
        status = process.wait(timeout=5)
        log, = root.glob("Library/Application Support/DevDesk/runtime/*/host.log")
        return status, text.decode().replace("\r\n", "\n"), log

    def test_a_terminal_shows_the_address_and_the_log_keeps_the_rest(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            body = "print('address', flush=True)\nprint('diagnostic', file=sys.stderr)\n"
            status, shown, log = self.at_terminal(root, body)
            self.assertEqual((status, shown), (0, "address\n"))
            kept = log.read_text()
            self.assertIn("diagnostic", kept)
            self.assertIn('"event": "started"', kept)
            self.assertEqual(log.stat().st_mode & 0o777, 0o600)
            self.at_terminal(root, body)
            self.assertEqual(log.with_name("host.previous.log").read_text(), kept)

    def test_a_host_that_fails_says_why_in_the_terminal(self):
        with tempfile.TemporaryDirectory() as directory:
            status, shown, log = self.at_terminal(
                Path(directory), "print('port in use', file=sys.stderr)\nsys.exit(1)\n")
            self.assertEqual(status, 1)
            self.assertIn("port in use", shown)
            self.assertIn(str(log), shown)

    def test_preserves_authorized_path_across_rebuilds(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "worker"
            base = [sys.executable, "-c", WRAPPER, str(LAUNCHER), str(root), str(binary)]
            binary.write_text(
                "#!" + sys.executable + "\n"
                "import sys, time\n"
                "print(sys.argv[0], flush=True)\n"
                "if '--authorize-credential' not in sys.argv: time.sleep(30)\n"
            )
            binary.chmod(0o700)
            output = root / "launcher.log"
            with output.open("w") as log:
                process = subprocess.Popen(
                    [*base, "--data", "./data"], cwd=root, stdin=subprocess.DEVNULL,
                    stdout=log, stderr=subprocess.STDOUT, start_new_session=True,
                )
                try:
                    deadline = time.monotonic() + 5
                    while not (paths := [
                        line for line in output.read_text().splitlines() if line.startswith("/")
                    ]):
                        self.assertIsNone(process.poll(), output.read_text())
                        self.assertLess(time.monotonic(), deadline, output.read_text())
                        time.sleep(0.01)
                    executable = Path(paths[0])
                    original = executable.read_bytes()
                    binary.write_text(
                        "#!" + sys.executable + "\n"
                        "import sys\n"
                        "print(sys.argv[0], flush=True)\n"
                        "print('rebuilt-host', flush=True)\n"
                    )
                    duplicate = subprocess.run(
                        [*base, "--data", str(root / "data")], cwd=root, capture_output=True,
                        text=True, timeout=5,
                    )
                    self.assertNotEqual(duplicate.returncode, 0)
                    self.assertIn("已由启动器运行", duplicate.stderr)
                    self.assertEqual(executable.read_bytes(), original)
                    authorization = subprocess.run(
                        [*base, "--data", str(root / "data"), "--authorize-credential", "github"],
                        cwd=root, capture_output=True, text=True, timeout=5, check=True,
                    )
                    self.assertEqual(authorization.stdout.strip(), str(executable))
                    version = subprocess.run(
                        [*base, "--data", str(root / "data"), "--version"],
                        cwd=root, capture_output=True, text=True, timeout=5, check=True,
                    )
                    self.assertIn("rebuilt-host", version.stdout)
                    self.assertEqual(executable.read_bytes(), original)
                    process.send_signal(signal.SIGTERM)
                    self.assertEqual(process.wait(timeout=5), 128 + signal.SIGTERM)
                finally:
                    if process.poll() is None:
                        os.killpg(process.pid, signal.SIGKILL)
                        process.wait(timeout=5)
            rebuilt = subprocess.run(
                [*base, "--data", str(root / "data")], cwd=root,
                capture_output=True, text=True, timeout=5, check=True,
            )
            self.assertEqual(rebuilt.stdout.splitlines(), [str(executable), "rebuilt-host"])
            self.assertEqual(executable.read_bytes(), binary.read_bytes())


if __name__ == "__main__":
    unittest.main()
