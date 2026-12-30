#!/usr/bin/env python3
"""Inventory local DevDesk runs. Only 'clean RUN' can reap an abandoned lease."""
import argparse
import contextlib
import fcntl
import json
from pathlib import Path
import re
import subprocess
import sys
import uuid

MANAGER = "devdesk.managed-by=devdesk"
DATABASE = "/var/lib/postgresql/data"
PURPOSES = {"postgres", "store", "standby", "patroni", "etcd", "agent-node",
            "model-catalog", "protocol-probe", "agent", "worker", "claude-login", "claude-models",
            "mount-preflight", "mount-refresh", "scratch-tools", "harness-probe", "peer", "sandbox-probe"}


def registry():
    return Path.home() / ".local/state/devdesk/docker-runs"


def docker(*args):
    return subprocess.run(["docker", *args], capture_output=True, text=True,
                          timeout=45, check=True).stdout.rstrip("\n")


def labels(run, purpose):
    return {"devdesk.managed-by": "devdesk", "devdesk.run": run, "devdesk.purpose": purpose}


def verify(actual, expected):
    if not actual or any(actual.get(k) != v for k, v in expected.items()):
        raise ValueError("unverified resource, refused")


def inspect(kind, key):
    # Never retrieve container environments (credentials) or fall back to names.
    if kind == "container":
        if not re.fullmatch("[a-f0-9]{64}", key):
            raise ValueError("missing full container ID")
        if key not in docker("ps", "-aq", "--no-trunc", "--filter", "id=" + key).splitlines():
            return None
        template = "[{{json .Id}},{{json .Config.Labels}},{{json .Mounts}}]"
    else:
        if key not in docker("volume", "ls", "-q", "--filter", "name=" + key).splitlines():
            return None
        template = "[{{json .Name}},{{json .Labels}},{{json .CreatedAt}}]"
    identity, tags, details = json.loads(docker(kind, "inspect", "--format", template, key))
    if identity != key:
        raise ValueError("identity changed")
    return tags, details


def _reap(directory, purpose, *, abandoned):
    run = directory.name
    if purpose not in PURPOSES or not re.fullmatch("[0-9a-f]{32}", run):
        raise ValueError("unrecognized lease")
    expected = labels(run, purpose)
    cid = directory / "cid"
    ident = cid.read_text().strip() if cid.exists() else None
    current = inspect("container", ident) if ident is not None else None
    if current:
        verify(current[0], expected)
    volumes = []
    for receipt in directory.glob("volume-*"):
        key, destination, created = json.loads(receipt.read_text())
        if not re.fullmatch("[0-9a-f]{64}", key):
            raise ValueError("invalid volume ID")
        stored = inspect("volume", key)
        if not stored:
            continue
        verify(stored[0], expected)
        if created != stored[1]:
            raise ValueError("volume was replaced")
        users = docker("ps", "-aq", "--no-trunc", "--filter", "volume=" + key).splitlines()
        if set(users) - {ident}:
            raise ValueError("another container uses the volume")
        if current and not any(m.get("Name") == key and m["Destination"] == destination
                               for m in current[1]):
            raise ValueError("unexpected volume mount")
        volumes.append(key)
    if abandoned and not (current or volumes):
        raise ValueError("no matching resource on this Docker engine")
    if current:
        try:
            docker("rm", "-f", ident)
        except subprocess.CalledProcessError:
            # --rm may win between inspect and removal.
            if inspect("container", ident):
                raise
    for key in volumes:
        # No force or prune. Docker also refuses volumes attached after our check.
        docker("volume", "rm", key)
    for file in (cid, *directory.glob("volume-*"), directory / "owner"):
        file.unlink(missing_ok=True)
    directory.rmdir()


@contextlib.contextmanager
def lease(purpose, *destinations):
    """Hold the lock through creation, use and disposal, even across test failures."""
    if purpose not in PURPOSES:
        raise ValueError(purpose)
    run = uuid.uuid4().hex
    directory = registry() / run
    directory.mkdir(mode=0o700, parents=True)
    with (directory / "owner").open("x") as owner:
        fcntl.flock(owner, fcntl.LOCK_EX)
        owner.write(purpose)
        owner.flush()
        tags = labels(run, purpose)
        flags = [f"--label={k}={v}" for k, v in tags.items()]
        try:
            mounts = []
            for index, destination in enumerate(destinations):
                key = docker("volume", "create", *flags)
                actual, created = inspect("volume", key)
                verify(actual, tags)
                receipt = directory / f"volume-{index}"
                receipt.write_text(json.dumps([key, destination, created]))
                mounts.extend(["--mount", f"type=volume,src={key},dst={destination}"])
            yield [*flags, *mounts, "--cidfile", str(directory / "cid")]
        finally:
            _reap(directory, purpose, abandoned=False)


def clean(run):
    if not re.fullmatch("[0-9a-f]{32}", run):
        raise ValueError("expected a single run UUID without dashes")
    directory = registry() / run
    with (directory / "owner").open() as owner:
        try:
            fcntl.flock(owner, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise ValueError("run is active") from None
        _reap(directory, owner.read().strip(), abandoned=True)


def inventory():
    print("STATUS\tRUN\tPURPOSE\tTYPE\tNAME / ID")
    for command, target in [(("ps", "-a", "--no-trunc"), "container\t{{.Names}} / {{.ID}}"),
                            (("volume", "ls"), "volume\t{{.Name}}")]:
        template = ('{{.Label "devdesk.run"}}\t{{.Label "devdesk.purpose"}}\t' + target)
        lines = set()
        for selector in ("label=" + MANAGER, "name=devdesk-"):
            lines.update(docker(*command, "--filter", selector, "--format", template).splitlines())
        for line in sorted(lines):
            run, purpose, _ = line.split("\t", 2)
            status = {"local-integration": "compose", "tests": "host",
                      "harness": "host", "egress": "host"}.get(purpose, "unregistered")
            if re.fullmatch("[a-f0-9]{32}", run):
                try:
                    with (registry() / run / "owner").open() as owner:
                        fcntl.flock(owner, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        status = "unlocked"
                except BlockingIOError:
                    status = "active"
                except FileNotFoundError:
                    pass
            print(status, line, sep="\t")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("list")
    commands.add_parser("clean").add_argument("run")
    args = parser.parse_args()
    try:
        if args.command == "list":
            inventory()
        else:
            clean(args.run)
            print("Removed resources for", args.run)
    except (ValueError, OSError, subprocess.SubprocessError) as error:
        sys.exit(str(error))
