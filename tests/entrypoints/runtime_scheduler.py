"""Local scheduler acceptance. Use a disposable authority per scenario."""

import hashlib
import json
import os
import secrets
import subprocess
import tempfile
import uuid
from contextlib import ExitStack
from pathlib import Path

from domain_runtime import ROOT, infrastructure
from runtime_cutover import db
from runtime_pool import Pool, stop
from runtime_webhook import test_host


def barrier_package(pool):
    # Build a private two-source wait using the installed domain SDK.
    script = """
    import { zip, unzip } from "./sdk/domain/lib/zip.mjs";
    import { createHash } from "node:crypto";
    import fs from "node:fs";
    const path = process.argv[1];
    const entries = unzip(fs.readFileSync(path));
    const program = "runtime/worker.mjs";
    const manifest = JSON.parse(entries["manifest.json"]);
    const marker = "const { title } = input;";
    entries[program] = Buffer.from(entries[program].toString().replace(marker,
      marker + `
      if(title==="join"){
        if(!state) return {state:{joined:true},effect:{kind:"wait",sources:["child","callback"],seconds:600}};
        return {state:{done:true},effect:{kind:"complete",files:[],result:{title,signals:receipt.signals}}}
      }`));
    manifest.files[program] = createHash("sha256").update(entries[program]).digest("hex");
    entries["manifest.json"] = Buffer.from(JSON.stringify(manifest));
    fs.writeFileSync(path,zip(entries));
    """
    path = pool.root / "intake.zip"
    subprocess.run(
        ["node", "--input-type=module", "-e", script, path], cwd=ROOT, check=True
    )
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    pool.cfg.update(digest=digest, packages={digest: str(path)})


def reject(reason, call):
    try:
        call()
    except AssertionError as exc:
        assert reason in str(exc), exc
        return
    raise AssertionError(f"expected {reason}")


def submit(pool, title):
    return pool.rpc("submit", input={"title": title}, request_key=uuid.uuid4().hex)[
        "request_id"
    ]


def signals(pool, name):
    barrier_package(pool)
    pool.cfg.update(queue_limit=1)
    for role in ("child", "callback"):
        token = secrets.token_hex(24)
        pool.tokens[role] = token
        pool.cfg["tokens"][token] = {"role": "signal", "principal": role}
    ctrl = pool.start("control")
    rid = submit(pool, "join")

    def send(role, value=1, step=0, request=rid):
        return pool.rpc(
            "signal", role, request_id=request, step=step, fact={"answer": value}
        )

    before = send("child")
    reject("denied", lambda: send("requester"))
    reject("idempotency_conflict", lambda: send("child", 2))
    assert before == send("child")
    worker = pool.start("runtime")
    pool.public_wait(rid, "waiting_signals")
    assert before == send("child")
    assert pool.rpc("get", request_id=rid)["status"] == "waiting_signals"
    reject("queue_full", lambda: submit(pool, "next"))
    reject("stale", lambda: send("callback", step=1))
    stop(worker)
    stop(ctrl)
    pool.start("control")
    done = send("callback")
    assert send("callback") == done
    # Recover even with the queue projection dropped after the last signal.
    db(
        name,
        "-c",
        f"UPDATE runtime_record SET due=NULL WHERE kind='request' AND key='{rid}'",
    )
    agent = pool.start("runtime")
    result = pool.wait(rid, "completed")["result"]
    assert [r["source"] for r in result["signals"]] == ["child", "callback"]
    assert len({r["signal_id"] for r in result["signals"]}) == 2
    assert send("callback") == done
    events = [e["type"] for e in pool.rpc("events", "admin", request_id=rid)]
    assert events.count("signals.resolved") == events.count("request.completed") == 1
    stop(agent)
    # Both facts can beat wait registration without requiring notification.
    other = submit(pool, "join")
    send("callback", request=other)
    send("child", request=other)
    pool.start("runtime")
    pool.wait(other, "completed")
    second = [e["type"] for e in pool.rpc("events", "admin", request_id=other)]
    assert second.count("signals.resolved") == 1 and "signals.required" not in second
    return {"handoff": events, "before_wait": second}


def fairness(args, root, name, cfg):
    with ExitStack() as stack:
        members = []
        for tenant, project in [("a", "x"), ("a", "y"), ("b", "z")]:
            home = root / project
            home.mkdir()
            pool = stack.enter_context(Pool(home, cfg, args))
            pool.scope["project_id"] = project
            pool.cfg.update(tenant=tenant, project_id=project)
            pool.start("control")
            members.append(pool)
        jobs = [(p, submit(p, str(i))) for p in members for i in range(4)]
        paths = []
        for member in members[1:]:
            settings = {k: v for k, v in member.cfg.items() if k != "tokens"}
            member.path.write_text(json.dumps(settings))
            paths.append(str(member.path.resolve()))
        members[0].cfg["runtime_pool"] = paths
        members[0].start("runtime")
        for p, rid in jobs:
            p.wait(rid, "completed")
        order = db(
            name,
            "-c",
            "SELECT checkpoint->>'project_id' FROM runtime_history WHERE event->>'type'='request.started' ORDER BY (event->>'time_ms')::bigint",
        ).splitlines()
        assert order[:8] == list("xzyzxzyz"), order
        assert order[8:] == list("xyxy"), order
        return order


def exercise(args):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        with infrastructure(root) as (name, cfg):
            order = fairness(args, root, name, cfg)
            with Pool(root, cfg, args) as pool:
                waits = signals(pool, name)
    exe = test_host()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        with infrastructure(root) as (_, cfg), Pool(root, cfg, args) as pool:
            pool.cfg.update(
                scheduler_fixture=True, concurrency=1, retry_limit=1, lease_ms=10000
            )
            control = pool.start("control")
            submit(pool, "lease")
            stop(control)
            pool.path.write_text(json.dumps(pool.cfg))
            subprocess.run(
                [
                    exe,
                    "--exact",
                    "cluster::worker::local_scheduler_locks_and_gc",
                    "--ignored",
                ],
                env={**os.environ, "DEVDESK_CLUSTER_CONFIG": str(pool.path)},
                check=True,
                timeout=45,
            )
    result = {"order": order, "signals": waits, "post_lock_fence": True, "gc": True}
    (args.out / "scheduler.json").write_text(json.dumps(result, indent=2))
    print(result)
