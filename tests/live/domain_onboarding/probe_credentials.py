"""Remove matching session copies from one stopped, private onboarding trial."""

import argparse
import fcntl
import os
import re
import stat
import sys
from contextlib import ExitStack
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tests/live"))
from delivery_target import _codex_account

TRIALS = ROOT / "target/domain-onboarding"
UUID = re.compile("[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}")
# DSH creates this one local browser grant in an otherwise fresh session.
# A file containing any additional provider, user login or custom YAML must stay.
DSH_BROWSER_GRANT = re.compile(
    rb"version: 1\nrecords:\n  client-connection/browser-session:\n"
    rb"    kind: grant\n    payload:\n      version: 1\n"
    rb"      secret: [A-Za-z0-9_-]{43}\n?"
)


def _check(condition):
    if not condition:
        raise ValueError("Refusing cleanup outside a stopped, private test Host")


def _directories(root, name):
    for child in root.iterdir():
        if not name.fullmatch(child.name):
            continue
        _check(not child.is_symlink())
        if child.is_dir():
            yield child


def _directory(root, *parts):
    for part in parts:
        root = root / part
        _check(not root.is_symlink())
        if not root.is_dir():
            return None
    return root


def _states(data, stack):
    for domain in _directories(data, re.compile("[a-z][a-z0-9-]*")):
        projects = _directory(domain, "projects")
        if projects is None:
            continue
        for project in _directories(projects, UUID):
            lock = project / ".devdesk.lock"
            if lock.exists() or lock.is_symlink():
                _lock(lock, stack)
            sessions = _directory(project, "execution", "sessions")
            if sessions is None:
                continue
            for session in _directories(sessions, UUID):
                for name in ("codex", "pi", "dsh"):
                    folder = _directory(session, "state", name)
                    if folder is not None:
                        yield folder


def _lock(path, stack):
    _check(not path.is_symlink() and path.is_file())
    fd = os.open(path, os.O_RDWR | os.O_NOFOLLOW)
    stack.callback(os.close, fd)
    _check(os.fstat(fd).st_nlink == 1)
    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)


def clean_session_credentials(out, auth, *, created_after_ns=None):
    """Keep session history. Remove only session login copies for this probe account."""
    out = out.absolute()
    _check(out != TRIALS and out.is_relative_to(TRIALS) and out.resolve() == out)
    _check(
        out.is_dir()
        and out.stat().st_uid == os.geteuid()
        and not out.stat().st_mode & 0o077
    )
    _check(not (out / "ready.json").exists() and not (out / "ready.json").is_symlink())
    for marker in ("host.log", "sources.json", "active.json"):
        path = out / marker
        _check(path.is_file() and not path.is_symlink())
    data = _directory(out, "data")
    _check(data is not None)
    core = _directory(data, "core")
    _check(core is not None)
    marker = core / ".devdesk-dataset"
    _check(
        not marker.is_symlink()
        and marker.read_bytes() == b"devdesk-profile-runtime-v2\n"
    )
    home = core / "credentials/codex"
    pending = []
    with ExitStack() as stack:
        _lock(core / ".devdesk.lock", stack)
        source = None
        for folder in _states(data, stack):
            name = ".credentials.yaml" if folder.name == "dsh" else "auth.json"
            path = folder / name
            _check(not path.is_symlink())
            if not path.exists():
                continue
            _check(path.is_file() and folder.resolve() == folder)
            parent = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            stack.callback(os.close, parent)
            with os.fdopen(
                os.open(name, os.O_RDONLY | os.O_NOFOLLOW, dir_fd=parent), "rb"
            ) as file:
                info = os.fstat(file.fileno())
                if created_after_ns is not None and info.st_ctime_ns < created_after_ns:
                    continue
                _check(
                    stat.S_ISREG(info.st_mode)
                    and info.st_nlink == 1
                    and info.st_uid == os.geteuid()
                )
                _check(not info.st_mode & 0o077 and info.st_size <= 1024 * 1024)
                body = file.read()
            if folder.name == "pi":
                # Only the empty object supplied by the managed Pi worker.
                _check(body.strip() == b"{}")
            elif folder.name == "dsh":
                _check(DSH_BROWSER_GRANT.fullmatch(body) is not None)
            else:
                if source is None:
                    with auth.open("rb") as original:
                        source = os.fstat(original.fileno())
                        account = _codex_account(home, original.read())
                _check(not os.path.samestat(info, source))
                _check(_codex_account(home, body) == account)
            pending.append((parent, name, info))
        # Check the complete set before deleting any member.
        for parent, name, info in pending:
            current = os.stat(name, dir_fd=parent, follow_symlinks=False)
            _check(
                os.path.samestat(current, info)
                and current.st_nlink == 1
                and current.st_ctime_ns == info.st_ctime_ns
            )
            os.unlink(name, dir_fd=parent)
    return len(pending)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--auth", type=Path, default=Path.home() / ".codex/auth.json")
    args = parser.parse_args()
    print("Removed session copies", clean_session_credentials(args.output, args.auth))
