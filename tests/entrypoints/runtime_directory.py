"""Run a multi-tenant directory on isolated real controls and runtime processes."""

import argparse
import hashlib
import json
import os
import runpy
import shlex
import shutil
import signal
import subprocess
import tempfile
import time
import urllib.error
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from itertools import pairwise
from pathlib import Path
from unittest.mock import patch
from urllib.request import Request, urlopen

from domain_runtime import ROOT, infrastructure, port, until
from runtime_binding import package
from runtime_cutover import db
from runtime_pool import Pool, crash, post, stop
from runtime_release import _sign

build = runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"]


def digest(value):
    return hashlib.sha256(json.dumps(value, separators=(",", ":")).encode()).hexdigest()


def private(path, body):
    path.touch(mode=0o600)
    path.write_text(json.dumps(body))
    return str(path)


def runtime_cfg(pool):
    return {k: v for k, v in pool.cfg.items() if k not in ("catalog", "tokens")}


def service(pool, package_path, project):
    d = hashlib.sha256(package_path.read_bytes()).hexdigest()
    pool.scope["project_id"] = project
    pool.cfg.update(project_id=project, packages={d: str(package_path)}, digest=d)


def create(stack, home, cfg, args, project):
    place = home / project
    place.mkdir()
    return stack.enter_context(Pool(place, dict(cfg), args))


def merchant(stack, root, source, cfg, args):
    path = root / "payment.zip"
    build(path, customize=package)
    identity = db(source, "-c", "select system_identifier from pg_control_system()")
    pools = []
    for i in range(3):
        p = create(stack, root, cfg, args, f"store{i}")
        service(p, path, f"store{i}")
        p.cfg.update(
            arbitration={
                "space": "merchant" if i < 2 else "other",
                "system_id": identity,
                "database": "postgres",
                "targets": ["local"],
            },
            transaction_targets={
                "transfer": {
                    "target": "local",
                    "currency": "CNY",
                    "key_namespace": "register.transfer",
                    "idempotent": True,
                    "lookup": True,
                    "close_attempt": True,
                    "atomic": False,
                    "compensate": True,
                    "result_lookup": False,
                    "max_units": 10000,
                }
            },
        )
        p.start("control")
        p.start("runtime")
        pools.append(p)
    deadline = int(time.time() * 1000) + 600000

    def charge(p):
        rid = p.rpc(
            "submit",
            input={"order": "shared-key", "deadline": deadline},
            request_key="order-one",
        )["request_id"]

        def finished():
            view = p.rpc("get", request_id=rid)
            return view["status"] if view["status"] in ("blocked", "failed") else None

        return until(finished, 30)

    with ThreadPoolExecutor(3) as ex:
        states = list(ex.map(charge, pools))
    assert sorted(states[:2]) == ["blocked", "failed"] and states[2] == "blocked", (
        states
    )
    assert (
        db(
            source,
            "-c",
            "SELECT count(*) FROM runtime_record WHERE kind='shared_occupation'",
        )
        == "2"
    )
    return states


def caller(directory, manifest):
    manifest["services"][0]["dependencies"] = [
        {"service": "peer-register.register", "version": 1}
    ]
    manifest["services"][0]["resources"]["execution_v1"] = {
        "version": 1,
        "effects": ["call", "complete"],
        "external_services": {"peer-register.register": 1},
    }
    with (directory / "runtime/worker.mjs").open("a") as f:
        f.write("""
handlers["intake-register.register"]=({input,state,receipt})=>{
 if (!state) return {state:{pending:true},effect:{kind:"call",service:"peer-register.register",
    call_key:"check",call_revision:1,version:1,input,budget:1,interaction_mode:"none"}};
 if (receipt?.status!=="completed") throw Error("missing transfer");
 return {state:null,effect:{kind:"complete",files:[],result:receipt.result}};
};
""")


def refusing(directory, _):
    """The called service does not accept the title `refuse`."""
    with (directory / "runtime/worker.mjs").open("a") as f:
        f.write("""
const accepting=handlers["peer-register.register"];
handlers["peer-register.register"]=(args)=>args.input.title==="refuse"
 ? {state:{},effect:{kind:"fail",message:"供应商已停用"}} : accepting(args);
""")


def peers(stack, root, cfg, args, mode, secondary):
    """A deployment that calls another one. Only the control of the child runs yet."""
    parent = create(stack, root, cfg, args, mode + "parent")
    child = create(stack, root, secondary, args, mode + "child")
    child.scope["service"] = child.cfg["service"] = "peer-register.register"
    parent_path = root / (mode + "-parent.zip")
    child_path = root / (mode + "-child.zip")
    build(parent_path, customize=caller)
    build(child_path, domain="peer-register", customize=refusing)
    service(parent, parent_path, mode + "parent")
    service(child, child_path, mode + "child")
    _sign(parent)
    _sign(child)
    parent.cfg.update(
        capability_snapshot={
            "version": 1,
            "source": "directory",
            "expires_at": int(time.time() * 1000) + 600000,
            "grants": [
                "handler:intake-register.register",
                "effects:call",
                "effects:complete",
                "external:peer-register.register@1",
                "dependency:peer-register.register@1",
            ],
        }
    )
    sender = digest([parent.cfg["namespace"], parent.cfg["tenant"]])
    child.cfg["delegators"] = {
        sender: {
            "service": parent.cfg["service"],
            "project_id": parent.cfg["project_id"],
            "compute": True,
        }
    }
    parent.cfg["limits"] = child.cfg["limits"] = {"tenant": {"running": 1}}
    child.start("control")
    peer_path = private(root / (mode + "-grant.json"), runtime_cfg(child))
    parent.cfg.update(
        dependencies={
            child.cfg["service"]: dict(
                transport=mode,
                **{
                    k: child.cfg[k]
                    for k in ("namespace", "version", "project_id", "digest")
                },
            )
        },
        delegate_files={child.cfg["service"]: peer_path},
    )
    return parent, child


def delegate(stack, root, cfg, args, mode, secondary):
    parent, child = peers(stack, root, cfg, args, mode, secondary)
    withdrawals = root / (mode + "-withdraw.json")
    private(withdrawals, {"version": 1})
    parent.cfg["withdrawals_file"] = str(withdrawals)
    original = parent.start("control")
    parent.start("runtime")
    first = parent.rpc("submit", input={"title": "abort"}, request_key="stop")[
        "request_id"
    ]
    parent.wait(first, "waiting_child")
    parent.rpc("cancel", request_id=first, command_id="stop-first")
    parent.wait(first, "cancelled")
    revoked = parent.rpc("submit", input={"title": "withdraw"}, request_key="withdraw")[
        "request_id"
    ]
    parent.wait(revoked, "waiting_child")
    until(lambda: child.rpc("health", "admin")["active"] == 1)
    private(withdrawals, {"version": 1, "digests": [parent.cfg["digest"]]})
    parent.wait(revoked, "cancelled")
    until(lambda: child.rpc("health", "admin")["active"] == 0)
    private(withdrawals, {"version": 1})
    rid = parent.rpc("submit", input={"title": "transfer"}, request_key="forward")[
        "request_id"
    ]
    parent.wait(rid, "waiting_child")
    until(lambda: child.rpc("health", "admin")["active"] == 1)
    stop(original)
    child.start("runtime")
    until(lambda: child.rpc("health", "admin")["active"] == 0)
    parent.start("control")
    assert parent.wait(rid, "completed")["result"]["title"] == "transfer"
    history = parent.archive(rid)["events"]
    assert sum(e["type"] == "delegation.accepted" for e in history) == 1
    refused = parent.rpc("submit", input={"title": "refuse"}, request_key="refuse")
    ended = until(
        lambda: (r := parent.rpc("get", request_id=refused["request_id"]))["status"]
        == "failed"
        and r
    )
    assert ended["error"]["code"] == "delegate_not_completed", ended
    assert ended["error"]["cause"]["code"] == "domain_service_rejected", ended
    return [e["type"] for e in history]


def directory(stack, home, cfg, args):
    one = create(stack, home, cfg, args, "one")
    two = create(stack, home, cfg, args, "two")

    def multi(package, manifest):
        alias = "intake-register.lookup"
        manifest["runtime"]["handlers"][alias] = {}
        manifest["services"].append(
            dict(manifest["services"][0], id=alias, handler=alias)
        )
        with (package / "runtime/worker.mjs").open("a") as stream:
            stream.write(
                '\nhandlers["intake-register.lookup"]=handlers["intake-register.register"];\n'
            )

    path = home / "multi.zip"
    build(path, customize=multi)
    service(one, path, "one")
    _sign(one)
    more = create(stack, home, cfg, args, "lookup")
    more.scope.update(project_id="one", service="intake-register.lookup")
    more.cfg.update(
        more.scope,
        tenant="demo",
        digest=one.cfg["digest"],
        packages=one.cfg["packages"],
        trusted_keys=one.cfg["trusted_keys"],
    )
    more.start("control")
    more.start("runtime")
    more.wait(
        more.rpc("submit", input={"title": "lookup"}, request_key="alias")[
            "request_id"
        ],
        "completed",
    )
    two.cfg["tenant"] = "other"
    two.cfg.update(
        limits={"tenant": {"queue": 1, "running": 1, "bytes": 1000000}},
        locality_ms=500,
        host_id="node-2",
        control_policy={"version": 1},
    )
    two.start("control")
    peer = private(home / "second.json", two.cfg)
    one.cfg["catalog"] = {
        "second": peer,
        "lookup": private(home / "lookup.json", more.cfg),
    }
    preview = runpy.run_path(str(ROOT / "scripts/domain/catalog.py"))["preview"]
    assert len(preview(private(home / "catalog.json", one.cfg))) == 3
    try:
        preview(
            private(
                home / "duplicated.json", dict(one.cfg, catalog={"x": peer, "y": peer})
            )
        )
    except ValueError as error:
        assert "duplicate" in str(error)
    else:
        raise AssertionError("duplicate scope admitted")
    one.start("control")
    base = one.url
    old = two.url
    two.url = base + "/services/second"

    def visible(p):
        request = Request(
            base + "/catalog",
            headers={"Authorization": "Bearer " + p.tokens["requester"]},
        )
        return json.load(urlopen(request, timeout=3))["services"]

    assert [x["base"] for x in visible(one)] == [""]
    assert [x["base"] for x in visible(two)] == ["/services/second"]
    first = two.rpc("submit", input={"title": "file-parity"}, request_key="local")
    rid = first["request_id"]
    assert first["events"].startswith("/services/second/service/events?")
    try:
        two.rpc("submit", input={"title": "too many"}, request_key="denied")
    except AssertionError as exc:
        assert "group_limit" in str(exc), exc
    else:
        raise AssertionError("tenant quota bypass")
    try:
        post(
            two.url,
            one.tokens["requester"],
            "/rpc",
            {"method": "service.get", "params": dict(two.scope, request_id=rid)},
        )
    except AssertionError as exc:
        assert "denied" in str(exc), exc
    else:
        raise AssertionError("tenant leak")
    two.start("runtime")
    one.start("runtime")
    other = one.rpc("submit", input={"title": "free"}, request_key="other")
    one.wait(other["request_id"], "completed")
    two.wait(rid, "completed")
    history = two.archive(rid)["events"]
    assert len({x["node"] for x in history if x["type"] == "request.started"}) == 1
    ops = runpy.run_path(str(ROOT / "scripts/domain/ops.py"))["inspect"]
    profile = Path(
        private(
            home / "ops.json",
            {"endpoint": two.url, "token": two.tokens["admin"], "scope": two.scope},
        )
    )
    summary = ops(profile, rid, "pause", 0, "stop")
    assert summary["receipt"]["paused"] and "file-parity" not in json.dumps(summary)
    assert ops(profile, None, "pause", 0, "stop")["receipt"] == summary["receipt"]
    try:
        two.rpc("submit", input={"title": "paused"}, request_key="new")
    except AssertionError as exc:
        assert "service_paused" in str(exc)
    else:
        raise AssertionError("pause bypass")
    assert not ops(profile, None, "resume", 1, "start")["receipt"]["paused"]
    assert two.rpc("health", "admin")["admission"]["revision"] == 2

    def waits(field):
        """A Control with another file takes no calls and names the field."""
        settings = dict(two.cfg, node="other", bootstrap=False)
        number = port()
        env = {**os.environ, "DEVDESK_CLUSTER_CONFIG": private(home / field, settings)}
        with (two.out / f"differs-{field}.log").open("wb") as log:
            process = subprocess.Popen(
                [two.host, "--role", "control", "--port", str(number)],
                env=env,
                stderr=subprocess.STDOUT,
                stdout=log,
            )
        two.callback(stop, process)

        def named():
            try:
                urlopen(f"http://127.0.0.1:{number}/health", timeout=2)
            except urllib.error.HTTPError as error:
                found = json.load(error)
                return found.get("reason") == "configuration_differs" and found
            raise AssertionError(f"a Control works with another {field}")

        assert until(named)["fields"] == [field]
        stop(process)

    two.cfg["internal_services"] = {"undeclared": {"version": 1}}
    waits("internal_services")
    del two.cfg["internal_services"]
    two.cfg["control_policy"]["version"] = 2
    waits("control_policy")
    two.url = old
    assert (
        two.rpc("submit", input={"title": "file-parity"}, request_key="local")[
            "request_id"
        ]
        == rid
    )
    return {"visible": len(visible(two)), "quota_and_isolation": True}


def progress(stack, home, cfg, args, source):
    p = create(stack, home, cfg, args, "progress")
    p.cfg.update(lease_ms=2400, stall_ms=1500, locality_ms=700, host_id="hot")
    p.start("control")
    tools = home / "delay"
    tools.mkdir()
    mark, armed = tools / "started", tools / "armed"
    wrapper = tools / "curl"
    wrapper.write_text(
        f"#!/bin/sh\nif [ -e {shlex.quote(str(armed))} ]; then\n  touch "
        + shlex.quote(str(mark))
        + "\n  sleep 7\nfi\nexec "
        + shlex.quote(shutil.which("curl"))
        + ' "$@"\n'
    )
    wrapper.chmod(0o700)
    with patch.dict(os.environ, PATH=str(tools) + ":" + os.environ["PATH"]):
        old = p.start("runtime")
    # The handlers take longer to come up than a step may stand still here.
    first = p.rpc("submit", input={"title": "file-parity"}, request_key="first")
    p.wait(first["request_id"], "completed")
    armed.touch()
    rid = p.rpc("submit", input={"title": "file-parity"}, request_key="stall")[
        "request_id"
    ]
    until(mark.exists, 10)

    def stalled():
        report = p.rpc("health", "admin")
        return report if "stalled" in report["alerts"] else None

    result = until(stalled, 8)

    def row(key):
        return json.loads(
            db(
                source,
                "-c",
                f"SELECT body FROM runtime_record WHERE kind='request' AND key='{key}'",
            )
        )

    record = row(rid)
    assert record["until"] > record["progress_at"] + p.cfg["lease_ms"]
    p.cfg.update(host_id="cold")
    fresh = p.start("runtime")
    p.wait(rid, "completed")
    moved = row(rid)
    assert moved["epoch"] > record["epoch"] and moved["node"] != record["node"]
    assert (
        len([e for e in p.archive(rid)["events"] if e["type"] == "request.completed"])
        == 1
    )
    stop(old)

    def wait_request(key):
        return p.rpc("submit", input={"title": "file-parity"}, request_key=key)[
            "request_id"
        ]

    stay = wait_request("cache-hit")
    p.wait(stay, "completed")
    warm = row(stay)
    assert warm["resumed_local"] is True
    def caught(key):
        record = row(key)
        return record["status"] == "queued" and record.get("node")

    # The node goes on at once, so it is frozen before anybody can say where the request stands.
    for attempt in range(50):
        travel = wait_request(f"cache-miss-{attempt}")
        until(lambda: caught(travel) or row(travel)["status"] == "completed")
        fresh.send_signal(signal.SIGSTOP)
        if caught(travel):
            break
        fresh.send_signal(signal.SIGCONT)
        p.wait(travel, "completed")
    else:
        raise AssertionError("the node was never caught between two steps")
    crash(fresh)
    p.cfg.update(host_id="elsewhere")
    p.start("runtime")
    p.wait(travel, "completed")
    # Later steps go on where the request has moved to, so every start is looked at.
    starts = [
        e["checkpoint"]
        for e in p.archive(travel)["events"]
        if e["type"] == "request.started"
    ]
    moves = [(a, b) for a, b in pairwise(starts) if a["node"] != b["node"]]
    [(_, cold)] = moves
    assert cold["resumed_local"] is False
    assert all(b["resumed_local"] for a, b in pairwise(starts) if a["node"] == b["node"])
    return {
        "alerts": result["alerts"],
        "lease_losses": moved["epoch"] - record["epoch"],
        "resumed_local": 1,
        "migrated": 1,
        "wait_ms": [warm["resume_queue_ms"], cold["resume_queue_ms"]],
    }


def run(args):
    args.out.mkdir(exist_ok=True, parents=True)
    args.topology = "machines"
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as shared:
        root = Path(tmp)
        source, cfg = shared.enter_context(infrastructure(root))
        results = {}
        for part in args.parts.split(","):
            # Keep the database and its history across cases. Only the actors
            # within the current case should be polling it and holding sessions.
            with ExitStack() as stack:
                if part == "directory":
                    results[part] = directory(stack, root, cfg, args)
                elif part == "progress":
                    results[part] = progress(stack, root, cfg, args, source)
                elif part == "merchant":
                    results[part] = merchant(stack, root, source, cfg, args)
                else:
                    secondary = cfg
                    if part == "outbox":
                        extra = root / "remote"
                        extra.mkdir()
                        _, secondary = stack.enter_context(infrastructure(extra))
                    results[part] = delegate(stack, root, cfg, args, part, secondary)
            print(part, results[part], flush=True)
        (args.out / "directory.json").write_text(json.dumps(results))


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    p.add_argument("--parts", default="directory,merchant,local,outbox,progress")
    run(p.parse_args())
