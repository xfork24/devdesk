"""Independent Control and Runtime processes and HTTP assertions, isolated credentials."""

import base64
import hashlib
import json
import os
import secrets
import subprocess
import sys
import urllib.error
import urllib.request
import uuid
from contextlib import ExitStack
from zipfile import ZipFile

from domain_runtime import ROOT, port, until


def post(url, token, path, payload):
    req = urllib.request.Request(
        url + path,
        data=json.dumps(payload).encode(),
        headers={
            "Content-Type": "application/json",
            "Authorization": "Bearer " + token,
        },
    )
    try:
        with urllib.request.urlopen(req, timeout=60) as response:
            return json.load(response)
    except urllib.error.HTTPError as exc:
        raise AssertionError((exc.code, exc.read()[:300])) from exc


def stop(proc):
    """An orderly stop within the limit of scripts/domain/deploy/devdesk@.service."""
    if proc.poll() is None:
        proc.terminate()
        proc.wait(timeout=45)


def works(pool, runtime):
    """A Runtime opens the database after its handlers have run once in a container."""
    log = pool.out / f"runtime-{runtime.args[-1]}.log"
    return '"tenants.not_separated"' in log.read_text()


def at_work(pool, runtime):
    """Returns the Runtime once it can claim. Docker decides how long that first container takes, so
    a limit on what the Runtime does afterwards must not start before."""
    until(lambda: runtime.poll() is not None or works(pool, runtime), 120)
    assert runtime.poll() is None, "the Runtime ended before it could claim"
    return runtime


def crash(proc):
    """The process is gone at once. Its lease stays until it expires."""
    proc.kill()
    proc.wait(timeout=10)


def shipped(package, service):
    """The newest version of the service the package holds."""
    with ZipFile(package) as archive:
        services = json.loads(archive.read("manifest.json"))["services"]
    return max(row["version"] for row in services if row["id"] == service)


class Pool(ExitStack):
    def __init__(self, root, cfg, args, service="intake-register.register"):
        super().__init__()
        self.root = root
        self.out = args.out.resolve()
        self.isolated = getattr(args, "topology", "processes") == "machines"
        self.fresh = True
        self.processes = []
        self.host = args.host.resolve()
        self.sdk = ROOT / "sdk/domain"
        self.tokens = {
            role: secrets.token_hex(24)
            for role in (
                "admin",
                "worker",
                "requester",
                "reviewer",
                "observer",
                "compensator",
                "approver",
            )
        }
        fixture = service == "intake-register.register"
        version = 1 if fixture else shipped(args.report, service)
        self.scope = {"project_id": "test", "service": service, "version": version}
        self.cfg = dict(
            cfg,
            **self.scope,
            namespace=uuid.uuid4().hex,
            tenant="demo",
            generation=uuid.uuid4().hex,
            lease_ms=3000,
            stop_drain_ms=300,
            tokens={t: {"principal": r, "role": r} for r, t in self.tokens.items()},
        )
        if fixture:
            package = root / "intake.zip"
            subprocess.run(
                [sys.executable, ROOT / "tests/fixtures/intake/build.py", package],
                check=True,
            )
        else:
            package = args.report.resolve()
        digest = hashlib.sha256(package.read_bytes()).hexdigest()
        self.cfg.update(digest=digest, packages={digest: str(package)})
        self.path = root / "config.json"
        self.path.touch(mode=0o600)
        self.path.write_text(json.dumps(self.cfg))

    def start(self, role, **own):
        """`own`: what only the file of this process says."""
        number = port()
        label = f"{role}-{number}"
        home = self.root / label
        home.mkdir()
        conf = home / "cluster.json"
        conf.touch(mode=0o600)
        settings = dict(
            self.cfg, node=label, bootstrap=role == "control" and self.fresh
        )
        if self.isolated:
            import shutil

            settings["packages"] = {
                d: str(shutil.copyfile(path, home / (d + ".zip")))
                for d, path in self.cfg["packages"].items()
            }
        if role != "control":
            settings.pop("tokens", None)
        settings.update(own)
        conf.write_text(json.dumps(settings))
        with (self.out / f"{label}.log").open("wb") as log:
            proc = subprocess.Popen(
                [self.host, "--role", role, "--port", str(number)],
                cwd=home,
                env={
                    **os.environ,
                    "DEVDESK_CLUSTER_CONFIG": str(conf),
                    "DEVDESK_SDK": str(self.sdk),
                },
                stderr=subprocess.STDOUT,
                stdout=log,
            )
        proc.role = role
        self.processes.append(proc)
        self.callback(stop, proc)
        if role == "control":
            self.url = f"http://127.0.0.1:{number}"

            def ready():
                assert proc.poll() is None, f"startup failed: {label}"
                return (
                    urllib.request.urlopen(self.url + "/health", timeout=2).status
                    == 200
                )

            until(ready)
            self.fresh = False
        return proc

    def migrate(self, *options, database=None, host=None):
        """What the schema owner runs before processes of a new release start."""
        conf = self.root / f"owner-{uuid.uuid4().hex}.json"
        conf.touch(mode=0o600)
        conf.write_text(json.dumps({"database": database or self.cfg["database"]}))
        env = {**os.environ, "DEVDESK_CLUSTER_CONFIG": str(conf)}
        command = [host or self.host, "--role", "migrate", *options]
        return json.loads(subprocess.check_output(command, env=env))

    def rpc(self, method, role="requester", **params):
        return post(
            self.url,
            self.tokens[role],
            "/rpc",
            {"method": "service." + method, "params": dict(self.scope, **params)},
        )["result"]

    def wait(self, rid, status):
        def poll():
            r = self.rpc("get", request_id=rid)
            assert r["status"] != "failed", r
            return r if r["status"] == status else None

        return until(poll, 60)

    def public_wait(self, rid, status):
        """Compare the same persisted wait via public snapshot, feed and SSE."""
        from urllib.parse import urlencode

        from jsonschema import Draft202012Validator

        schema = json.loads((ROOT / "schemas/service-api.schema.json").read_text())

        def check(name, data):
            Draft202012Validator({**schema, "$ref": "#/$defs/" + name}).validate(data)

        def get(route, **query):
            url = (
                self.url
                + "/service/"
                + route
                + "?"
                + urlencode({**self.scope, **query})
            )
            headers = {"Authorization": "Bearer " + self.tokens["requester"]}
            return urllib.request.urlopen(
                urllib.request.Request(url, headers=headers), timeout=10
            )

        snapshot = self.wait(rid, status)
        check("ServiceSnapshot", snapshot)
        cursor = 0
        while True:
            with get("feed", cursor=cursor, wait=0) as response:
                page = json.load(response)
            check("ServiceFeedPage", page)
            match = next(
                (
                    e
                    for e in page["items"]
                    if e["request_id"] == rid and e["status"] == status
                ),
                None,
            )
            if match:
                break
            assert page["next_cursor"] > cursor, (snapshot, page)
            cursor = page["next_cursor"]
        with get("events", cursor=match["seq"] - 1, request_id=rid) as response:
            event = next(
                json.loads(line[5:]) for line in response if line.startswith(b"data:")
            )
        check("ServiceEvent", event)
        assert event == match, (event, match)
        evidence = {"status": snapshot["status"], "event": event, "feed": match}
        (self.out / f"{status}.json").write_text(json.dumps(evidence, indent=2))

    def archive(self, rid):
        entry = until(
            lambda: (e := self.rpc("archive", "admin", request_id=rid)).get("sha256")
            and e
        )
        parts = [entry]
        if "segments" in entry:
            parts = [
                self.rpc("archive", "admin", request_id=rid, segment=n)
                for n in range(len(entry["segments"]))
            ]
        raw = b"".join(base64.b64decode(part["content_base64"]) for part in parts)
        assert hashlib.sha256(raw).hexdigest() == entry["sha256"], entry
        data = json.loads(raw)
        assert data["request_id"] == rid
        assert data["events"][-1]["status"] == "completed"
        return data


def handoff(pool):
    control = pool.start("control")
    a = pool.start("runtime")
    args = {
        "input": {"title": "handoff"},
        "request_key": uuid.uuid4().hex,
        "interaction_mode": "interactive",
    }
    receipt = pool.rpc("submit", **args)
    rid = receipt["request_id"]
    assert pool.rpc("submit", **args) == receipt
    try:
        pool.rpc("submit", **dict(args, input={"title": "different"}))
    except AssertionError as exc:
        assert "idempotency_conflict" in str(exc)
    else:
        raise AssertionError("conflicting payload accepted")
    q = pool.wait(rid, "waiting_interaction")["interaction"]
    stop(a)
    pool.start("control")
    stop(control)
    pool.start("runtime")
    cmd = {
        "request_id": rid,
        "command_id": uuid.uuid4().hex,
        "interaction_id": q["interaction_id"],
        "revision": q["revision"],
        "answer": {},
        "action": "confirm",
    }
    ack = pool.rpc("respond", "reviewer", **cmd)
    assert pool.wait(rid, "completed")["result"] == {
        "confirmed": True,
        "title": "handoff",
    }
    assert pool.rpc("respond", "reviewer", **cmd) == ack
    events = pool.rpc("events", "admin", request_id=rid)
    nodes = {e["node"] for e in events if e["type"] == "request.started"}
    assert len(nodes) == 2
    assert len(pool.archive(rid)["events"]) == len(events)
    rid2 = pool.rpc("submit", **dict(args, request_key=uuid.uuid4().hex))["request_id"]
    pool.wait(rid2, "waiting_interaction")
    req = {"request_id": rid2, "command_id": uuid.uuid4().hex}
    assert pool.rpc("cancel", **req) == pool.rpc("cancel", **req)
    assert pool.rpc("get", request_id=rid2)["status"] == "cancelled"
    original = pool.url
    pool.start("control")
    revoke = {
        "principal": "reviewer",
        "role": "reviewer",
        "expected_epoch": 1,
        "command_id": uuid.uuid4().hex,
    }

    def apply():
        return post(
            pool.url,
            pool.tokens["admin"],
            "/rpc",
            {"method": "service.access.revoke", "params": dict(pool.scope, **revoke)},
        )["result"]

    applied = apply()
    pool.url = original
    assert apply() == applied and applied["epoch"] == 2
    try:
        pool.rpc("respond", "reviewer", **cmd)
    except AssertionError as exc:
        assert "denied" in str(exc)
    else:
        raise AssertionError("revoked principal read replay at old control")
    (pool.out / "handoff.json").write_text(json.dumps(events, indent=2))
    print(
        "B: submit, replay, conflicting payload, handoff, archive, cancel OK",
        flush=True,
    )
