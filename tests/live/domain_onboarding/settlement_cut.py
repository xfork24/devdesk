"""Test-only stop points for a sealed local copy of a reviewed final PR.

The merge cut follows a successful loopback compare-and-swap. The seal cut
uses a short, non-writing transaction to hold up the receiving project.
Never use these controls on a live or user-selected Host.
"""

import json
import os
import shutil
import sqlite3
import subprocess
import sys
import time
from contextlib import closing
from pathlib import Path

from engineering_approval import digest, reviewed_risks
from engineering_trial import DOMAIN, load, write
from settlement_trial import HERE, REVIEW

BASE = HERE.with_name("p5-j2-fixed-20261214")


def instrument(root, action):
    assert root.parent == REVIEW.resolve() and root.name.startswith(
        "fault-" + action + "-"
    )
    assert action in {"merge", "seal"}
    # The local test server is imported directly. Its real CAS and journal
    # write run before a marker can be produced by the wrapper.
    fixture = Path(__file__).resolve().parents[1] / "local_engineering_git.py"
    node = shutil.which("node")
    assert node and os.path.isabs(node)
    for tool in ("gh", "node"):
        driver = root / "bin" / tool
        source = f"""#!{sys.executable}
import importlib.util,json,os,subprocess,sys,time
from pathlib import Path
root = Path({str(root)!r})
assert root.resolve()==root and root.name.startswith("fault-")
active = {action!r}
def reached(kind, detail):
    with (root/(kind+"-events.log")).open("a") as stream:
        print(json.dumps(detail),file=stream,flush=True)
    ready = root/(kind+".ready")
    if kind==active and not ready.exists():
        ready.write_text("ready")
        for _ in range(600):
            if (root/(kind+".release")).is_file():
                return
            if os.getppid()==1:
                raise SystemExit(91)
            time.sleep(.1)
        raise SystemExit(92)
"""
        if tool == "gh":
            source += f"""
spec=importlib.util.spec_from_file_location("trial_git",{str(fixture)!r})
module=importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
serve=module.serve
def local(cfg,method,endpoint,args,body):
    assert Path(cfg["root"])==root
    result=serve(cfg,method,endpoint,args,body)
    if endpoint=="graphql" and body:
        (mutation,)=body["variables"]["input"]["refUpdates"]
        if mutation["name"]=="refs/heads/main":
            reached("merge",mutation)
    return result
module.serve=local
module.cli()
"""
        else:
            source += f"""
binary={node!r}
args=sys.argv[1:]
if len(args)<3 or not args[0].endswith("/cli/devdesk-domain.mjs") or args[1]!="sign":
    os.execv(binary,[binary,*args])
archive=Path(args[2]).resolve()
assert archive.is_relative_to(root)
assert Path(args[args.index("--key")+1]).resolve()==root/"publisher.ed25519.pem"
subprocess.run([binary,*args],check=True)
from hashlib import sha256
reached("seal",{{"sha256":sha256(archive.read_bytes()).hexdigest()}})
"""
        driver.write_text(source)
        driver.chmod(0o700)


def read_ticket(client):
    source = load(BASE / "sender.json")
    root = load(BASE / "launch.json")["execution_id"]
    (item,) = client.call("query.workflow_delegation", **source, root=root)["items"]
    return item


def state(root, receiver, key):
    folder = "software-development" if receiver else DOMAIN
    project = load(BASE / ("target.json" if receiver else "sender.json"))["project_id"]
    path = root / "data" / folder / "projects" / project / "project.sqlite3"
    assert path.resolve().is_relative_to(root / "data") and path.is_file()
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
        rows = db.execute(
            "SELECT value,revision FROM extension_state WHERE key=?", (key,)
        ).fetchall()
        assert len(rows) <= 1
        if rows:
            val, rev = rows[0]
            return {"revision": rev, "value": json.loads(val)}
    return None


def final_head(root):
    return subprocess.check_output(
        ["git", "-C", root / "loopback/trial.git", "rev-parse", "main"], text=True
    ).strip()


def await_event(path, proc, seconds=180):
    deadline = time.monotonic() + seconds
    while not path.exists():
        if proc.poll() is not None or time.monotonic() >= deadline:
            raise RuntimeError("Fault cut not reached: " + str(path))
        time.sleep(0.25)


def cut(root, proc, client, action, token, opinion, risk_path=None):
    assert len(opinion.strip()) >= 18
    gate = load(BASE / "candidate-proof.json")
    reviewed = load(BASE / "approvals" / (token + ".json"))
    assert digest(reviewed) == gate["request"] == token
    assert reviewed["step"] == "approval"
    revision = gate["instances"][0]["candidate"]
    target = load(BASE / "target.json")
    ticket = read_ticket(client)["value"]
    assert (
        ticket["target_root"] == reviewed["scope"]["root"]
        and ticket["status"] == "running"
    )
    assert (
        ticket["request"]["destination"]
        == target["project_id"]
        == reviewed["scope"]["project"]
    )
    assert not state(root, True, "package:" + ticket["id"])
    view = client.call(
        "query.workflow_instance", **target, id=ticket["target_root"], view="detail"
    )
    step = next(s for s in view["runtime"]["steps"] if s["step"] == "approval")
    assert step["status"] == "waiting_confirmation"
    assert all(step[k] == reviewed[k] for k in ("outputs", "input_digest"))
    assert step["id"] == reviewed["execution_id"]
    payload = {
        k: reviewed[k] for k in ("step", "execution_id", "input_digest", "outputs")
    }
    items = reviewed_risks(reviewed["evidence"], risk_path, revision)
    if items:
        payload["acknowledgements"] = items
    payload.update(
        accept_result=False,
        reason="Codex，经授权仅代办本地隔离故障演练审批。" + opinion,
    )
    request = dict(
        **target,
        target=ticket["target_root"],
        expected_revision=view["record"]["revision"],
        payload=payload,
        command_id="synthetic-backup-" + digest(payload),
    )
    before = {
        "ticket": ticket,
        "commit": revision,
        "main": final_head(root),
        "request": request,
        "snapshot": token,
    }
    assert before["main"] != revision
    write(root / "pre-cut.json", before)
    signed = client.call("workflow.step.confirm", **request)
    assert signed["accepted"]
    write(root / "signed.json", signed)
    await_event(root / (action + ".ready"), proc)
    assert final_head(root) == revision
    if action == "merge":
        proc.kill()
        proc.wait(timeout=8)
    else:
        project = load(BASE / "sender.json")["project_id"]
        database = root / "data" / DOMAIN / "projects" / project / "project.sqlite3"
        assert database.is_file() and database.resolve().is_relative_to(root / "data")
        with closing(
            sqlite3.connect(database.as_uri() + "?mode=rw", uri=True, timeout=4)
        ) as guard:
            # Acquire a writer reservation, never write. The bundle is already
            # signed in the target. Block only transfer to its separate sender.
            guard.execute("BEGIN IMMEDIATE")
            try:
                (root / "seal.release").touch()
                deadline = time.monotonic() + 10
                while not state(root, True, "package:" + ticket["id"]):
                    assert time.monotonic() < deadline, "No target seal before deadline"
                    time.sleep(0.01)
                proc.kill()
                proc.wait(timeout=8)
            finally:
                guard.rollback()
    original = state(root, False, "out:" + ticket["id"])
    assert original["value"]["status"] == "running"
    persisted = state(root, True, "package:" + ticket["id"])
    assert (persisted is None) == (action == "merge")
    write(
        root / "cut.json",
        {
            "stop": action,
            "target_package": persisted,
            "prior_ticket": original,
            "exit": proc.returncode,
        },
    )
    return before


def recovered(root, client, before):
    ticket = before["ticket"]
    target = load(BASE / "target.json")
    deadline = time.monotonic() + 180
    latest = None
    while True:
        current = read_ticket(client)
        latest = current["value"]
        assert (
            latest["id"] == ticket["id"]
            and latest["target_root"] == ticket["target_root"]
        )
        view = client.call(
            "query.workflow_instance", **target, id=ticket["target_root"], view="detail"
        )
        write(root / "restored.json", {"ticket": current, "view": view})
        if latest["status"] in ("reported", "accepted") or time.monotonic() > deadline:
            break
        if latest["status"] in ("failed", "cancelled", "rejected") or view["runtime"][
            "status"
        ] in ("failed", "needs_reconciliation"):
            break
        time.sleep(2)
    assert latest["status"] in ("reported", "accepted"), latest.get("diagnostic")
    assert view["runtime"]["status"] == "completed"
    assert latest["report"]["package"]["commit"] == before["commit"] == final_head(root)
    receipt = state(root, True, "package:" + ticket["id"])
    assert receipt["revision"] == 1
    history = (root / "merge-events.log").read_text().splitlines()
    seals = (root / "seal-events.log").read_text().splitlines()
    assert len(history) == len(seals) == 1
    assert json.loads(history[0])["afterOid"] == before["commit"]
    assert (
        json.loads(seals[0])["sha256"] == latest["report"]["package"]["archive_sha256"]
    )
    assert latest["report"]["package"]["signature"]["status"] == "trusted"
    write(
        root / "verified.json",
        {
            "ticket": latest["id"],
            "report_digest": latest["report_digest"],
            "main": before["commit"],
            "seal": receipt,
            "writes": [len(history), len(seals)],
        },
    )
    print("Verified one merge and one signed package", latest["report_digest"])
