#!/usr/bin/env python3
"""Run macOS Hosts from a fixed, private signed copy for each data directory."""
from datetime import datetime, timezone
import filecmp
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile


FAILURE_LINES = 20


def lifecycle(event, log=None, **fields):
    print(
        json.dumps(
            {
                "type": "host_launcher",
                "event": event,
                "time": datetime.now(timezone.utc).isoformat(),
                "launcher_pid": os.getpid(),
                **fields,
            }
        ),
        file=log or sys.stderr,
        flush=True,
    )


def open_log(runtime, arguments):
    """The diagnostics of a serving Host started at a terminal go to a file.

    The terminal keeps what the operator needs: the key file and the address. Whoever
    captures the output gets the diagnostics there, as before. The log of the previous
    start is kept beside the current one."""
    if "--port" not in arguments or not (sys.stdout.isatty() and sys.stderr.isatty()):
        return None
    path = runtime / "host.log"
    if path.exists():
        os.replace(path, runtime / "host.previous.log")
    # Appending keeps the lines of the launcher and of the Host apart.
    return open(path, "a", encoding="utf-8", opener=lambda name, flags: os.open(name, flags, 0o600))


def runtime_directory(arguments):
    if "--setup" in arguments:
        identity = f"setup:{Path.cwd()}"
    else:
        values = zip(arguments, arguments[1:])
        data = next((value for name, value in values if name == "--data"), "data")
        identity = f"data:{Path(data).resolve()}"
    digest = hashlib.sha256(os.fsencode(identity)).hexdigest()
    root = Path.home() / "Library/Application Support/DevDesk/runtime"
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    runtime = root / digest
    runtime.mkdir(mode=0o700, exist_ok=True)
    if runtime.is_symlink():
        raise SystemExit("DevDesk Host 运行目录不能是符号链接。")
    return runtime


def verify_signature(executable):
    subprocess.run(
        ["/usr/bin/codesign", "--verify", "--strict", str(executable)],
        check=True,
    )


def publish_executable(binary, runtime):
    executable = runtime / "devdesk-host"
    if (not executable.is_symlink() and executable.is_file()
            and filecmp.cmp(binary, executable, shallow=False)):
        verify_signature(executable)
        return executable
    with tempfile.TemporaryDirectory(prefix=".host-", dir=runtime) as directory:
        staged = Path(directory) / "devdesk-host"
        shutil.copy2(binary, staged)
        staged.chmod(0o700)
        verify_signature(staged)
        os.replace(staged, executable)
    return executable


def run_child(executable, arguments, log=None):
    child = subprocess.Popen([str(executable), *arguments], stderr=log)
    signals = []
    lifecycle(
        "started",
        log,
        host_pid=child.pid,
        process_group=os.getpgrp(),
        session_id=os.getsid(0),
    )

    def forward(signum, _frame):
        signals.append(signum)
        lifecycle("signal_received", log, signal=signal.Signals(signum).name)
        if child.poll() is None:
            child.send_signal(signum)

    # SIGUSR1 asks the Host to finish its running turns and then stop.
    for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP, signal.SIGUSR1):
        signal.signal(signum, forward)
    try:
        status = child.wait()
    finally:
        if child.poll() is None:
            lifecycle("terminating_child", log, host_pid=child.pid)
            child.terminate()
            child.wait()
    if log and status and not signals:
        # It ended by itself: say why in the terminal after all.
        lines = Path(log.name).read_text(encoding="utf-8", errors="replace").splitlines()
        print("\n".join([*lines[-FAILURE_LINES:], f"DevDesk Host 已退出，完整日志 · {log.name}"]),
              file=sys.stderr, flush=True)
    lifecycle("exited", log, host_pid=child.pid, returncode=status)
    return status if status >= 0 else 128 - status


TRIAL_WORKBENCH = ("DEVDESK_TRIAL_WEB_ROOT", "DEVDESK_TRIAL_BROWSER_BIN")


def configure_trial_workbench(arguments, log=None):
    """Fill in the two Host settings of the page check when the operator left them out.

    An operator who runs the Host another way sets them directly. Without them a trial
    reports its page as not verified. A trial package never names a browser."""
    if "--port" not in arguments or any(os.environ.get(key) for key in TRIAL_WORKBENCH):
        return
    web = Path(__file__).resolve().parents[2] / "web"
    if not (web / "src/kit/ServiceWorkbench.tsx").is_file():
        return
    if not (web / "node_modules/playwright/package.json").is_file():
        lifecycle("trial_browser_unavailable", log, reason="playwright")
        return
    try:
        result = subprocess.run(
            ["node", "-p", "require('./node_modules/playwright').chromium.executablePath()"],
            cwd=web, env={k: os.environ[k] for k in ("HOME", "PATH", "PLAYWRIGHT_BROWSERS_PATH")
                          if k in os.environ},
            timeout=5, check=True, capture_output=True, text=True,
        )
        browser = Path(result.stdout.strip())
        if not (browser.is_absolute() and browser.is_file() and os.access(browser, os.X_OK)):
            raise FileNotFoundError("Chromium")
    except (OSError, subprocess.SubprocessError):
        lifecycle("trial_browser_unavailable", log, reason="chromium")
        return
    settings = dict(zip(TRIAL_WORKBENCH, (str(web), str(browser)), strict=True))
    os.environ.update(settings)
    lifecycle("trial_browser_ready", log, settings=settings)


def main():
    if len(sys.argv) < 2:
        raise SystemExit("Usage: run-host.py HOST_BINARY [HOST_ARGUMENTS...]")
    if not os.environ.get("DEVDESK_ENV_FILE"):
        default_env = Path.cwd() / ".env"
        if default_env.is_file() and not default_env.is_symlink():
            os.environ["DEVDESK_ENV_FILE"] = str(default_env)
    binary = Path(sys.argv[1]).resolve(strict=True)
    arguments = sys.argv[2:]
    if sys.platform != "darwin":
        configure_trial_workbench(arguments)
        os.execv(binary, [str(binary), *arguments])
    import fcntl

    operation = arguments[0] if arguments else None
    if (
        {"--help", "--version", "-V"}.intersection(arguments)
        or operation in {"capabilities", "sandbox-policy", "storage"}
    ):
        with tempfile.TemporaryDirectory(prefix="devdesk-host-") as directory:
            return run_child(publish_executable(binary, Path(directory)), arguments)

    runtime = runtime_directory(arguments)
    with (runtime / "launcher.lock").open("ab") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            if "--authorize-credential" not in arguments:
                raise SystemExit("此数据目录的 DevDesk Host 已由启动器运行。") from None
            executable = runtime / "devdesk-host"
            if not executable.is_file() or executable.is_symlink():
                raise SystemExit("请等待 DevDesk Host 启动后再授权钥匙串。") from None
            verify_signature(executable)
            return run_child(executable, arguments)
        executable = publish_executable(binary, runtime)
        log = open_log(runtime, arguments)
        configure_trial_workbench(arguments, log)
        return run_child(executable, arguments, log)


if __name__ == "__main__":
    raise SystemExit(main())
