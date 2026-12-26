"""Opt-in live business role. Synthetic input and a control-plane tool adapter."""

import hashlib
import json
import os
import runpy
import subprocess
import tempfile
import time
import uuid

from domain_runtime import ROOT
from runtime_pool import stop


def package(pool):
    def configure(package, manifest):
        target = "workflow.step.dispatch"
        manifest["requires"]["rpc"] = sorted({target, *manifest["requires"]["rpc"]})
        service = manifest["services"][0]
        service["operations"] = {
            "review": {
                "kind": "command",
                "target": target,
                "effect": "workflow",
                "input_schema": service["input_schema"],
                "fixed": {"role": "registrar", "spec": "decision"},
            }
        }
        service["resources"]["decision"] = {
            "type": "object",
            "required": ["decision"],
            "additionalProperties": False,
            "properties": {"decision": {"enum": ["register", "reject"]}},
        }
        with (package / "runtime/worker.mjs").open("a") as f:
            f.write("""
handlers["intake-register.register"] = ({input,state,receipt}) => state
  ? {state:null,effect:{kind:"complete",files:[],result:receipt.delivery}}
  : {state:{phase:"review"},effect:{kind:"workflow",operation:"review",input}};
""")

    path = pool.root / "agent.zip"
    runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"](
        path, customize=configure
    )
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    pool.cfg.update(digest=digest, packages={digest: str(path)})


def classify(claim, frozen, sandbox):
    prompt = 'Classify request as register or reject. If title contains registration (case insensitive), choose register. Otherwise choose reject. Respond with JSON only, {"decision":"register"} or {"decision":"reject"}.'
    response = subprocess.run(
        [
            "pi",
            "--print",
            "--no-session",
            "--no-tools",
            "--no-mcp",
            "--no-extensions",
            "--no-skills",
            "--no-prompt-templates",
            "--no-context-files",
            "--model",
            claim["model"],
            "--system-prompt",
            prompt,
            json.dumps(frozen),
        ],
        cwd=sandbox,
        env={k: v for k, v in os.environ.items() if not k.startswith("DEVDESK_")},
        capture_output=True,
        text=True,
        timeout=100,
        check=True,
    )
    delivery = json.loads(
        response.stdout.strip().removeprefix("```json").removesuffix("```")
    )
    assert delivery == {"decision": "register"}, str(delivery)[:250]
    return delivery


def denied(pool, method, role, expected, **args):
    try:
        pool.rpc(method, role, **args)
    except AssertionError as error:
        assert expected in str(error), error
        return
    raise AssertionError(f"unexpected tool access by {role}")


def exercise(pool, name):
    package(pool)
    agent = "test-registrar"
    changes = [
        {"resource": "intake", "expected": 1, "delta": -1},
        {"resource": "registered", "expected": 1, "delta": 1},
    ]
    bad_changes = [changes[0], {**changes[1], "expected": 99}]
    pool.cfg.update(
        agents={
            "registrar": {
                "principal": agent,
                "model": "zai-coding-cn/glm-5.3-flash",
                "tools": {
                    "round.input": {"kind": "input"},
                    "register": {"kind": "atomic", "changes": changes},
                    "subsequent": {
                        "kind": "atomic",
                        "changes": [{**v, "expected": 2} for v in changes],
                    },
                    "stale-snapshot": {"kind": "atomic", "changes": bad_changes},
                },
            }
        },
        agent_inventory={"intake": 2, "registered": 0},
    )
    for role, subject in [("worker", agent), ("observer", "other-agent")]:
        pool.cfg["tokens"][pool.tokens[role]] = {"role": "agent", "principal": subject}

    def inventory():
        # Independent target read, outside the model and outside its RPC surface.
        sql = "SELECT body->'inventory' FROM runtime_record WHERE kind='meta' AND key='transactions';"
        data = subprocess.check_output(
            ["docker", "exec", name, "psql", "-U", "postgres", "-Atq", "-c", sql],
            text=True,
        )
        return json.loads(data)

    def submit(title):
        request = pool.rpc(
            "submit", input={"title": title}, request_key=uuid.uuid4().hex
        )
        rid = request["request_id"]
        pool.wait(rid, "waiting_agent")
        claim = pool.rpc(
            "agent.claim", "worker", request_id=rid, command_id=uuid.uuid4().hex
        )
        assert claim["role"] == "registrar"
        assert claim["model"] == "zai-coding-cn/glm-5.3-flash"
        return rid, claim

    def request(rid, claim, tool):
        return {
            "request_id": rid,
            "round_id": claim["round_id"],
            "command_id": uuid.uuid4().hex,
            "grant": claim["grant"],
            "tool": tool,
        }

    pool.start("control")
    a = pool.start("runtime")
    rid, claim = submit("New registration request")
    stop(a)
    read = request(rid, claim, "round.input")
    scope = {"request_id": rid, "round_id": claim["round_id"]}
    for role in ("requester", "observer", "approver"):
        denied(pool, "agent.tool", role, "denied", **read)
    for override, reason in [
        ({"grant": "not-the-lease"}, "denied"),
        ({"round_id": "other"}, "stale"),
        ({"tool": "external.url"}, "denied"),
        ({"path": "other-round"}, "invalid_params"),
    ]:
        denied(pool, "agent.tool", "worker", reason, **{**read, **override})

    access = pool.rpc("agent.tool", "worker", **read)
    assert access["result"] == claim["input"] == {"title": "New registration request"}
    assert pool.rpc("agent.tool", "worker", **read) == access
    denied(
        pool,
        "agent.tool",
        "worker",
        "idempotency_conflict",
        **{**read, "tool": "register"},
    )

    # The live model receives the permitted input only. It has no tool or RPC
    # access. The adapter maps just this accepted classification to a named tool.
    with tempfile.TemporaryDirectory() as sandbox:
        delivery = classify(claim, access["result"], sandbox)
    write = request(rid, claim, delivery["decision"])
    denied(pool, "agent.provision", "worker", "denied", **scope)
    pool.rpc("agent.provision", "admin", **scope)
    original = inventory()
    assert original == {
        "intake": {"available": 2, "revision": 1},
        "registered": {"available": 0, "revision": 1},
    }

    def approve(tool, expected):
        args = {**scope, "tool": tool}
        plan = pool.rpc("agent.review_tool", "approver", **args)
        assert (
            plan["subject"]["changes"] == expected
            and plan["subject"]["principal"] == agent
        )
        denied(
            pool,
            "agent.approve_tool",
            "worker",
            "denied",
            **args,
            digest=plan["digest"],
        )
        denied(
            pool,
            "agent.approve_tool",
            "approver",
            "approval_mismatch",
            **args,
            digest="wrong",
        )
        approval = pool.rpc(
            "agent.approve_tool", "approver", **args, digest=plan["digest"]
        )
        assert (
            approval["principal"] == "approver" and approval["digest"] == plan["digest"]
        )
        return approval

    denied(pool, "agent.tool", "worker", "approval_required", **write)
    approve("stale-snapshot", bad_changes)
    denied(
        pool,
        "agent.tool",
        "worker",
        "revision_conflict",
        **request(rid, claim, "stale-snapshot"),
    )
    assert inventory() == original
    approval = approve("register", changes)
    denied(pool, "agent.tool", "worker", "invalid_params", **write, changes=bad_changes)
    receipt = pool.rpc("agent.tool", "worker", **write)
    pool.start("control")
    b = pool.start("runtime")
    assert receipt == pool.rpc("agent.tool", "worker", **write)
    assert receipt == pool.rpc(
        "agent.tool", "worker", **request(rid, claim, "register")
    )
    final = inventory()
    assert (
        receipt["result"]["changes"]
        == final
        == {
            "intake": {"available": 1, "revision": 2},
            "registered": {"available": 1, "revision": 2},
        }
    )

    args = {
        "request_id": rid,
        "command_id": uuid.uuid4().hex,
        "grant": claim["grant"],
        "delivery": delivery,
    }
    ack = pool.rpc("agent.deliver", "worker", **args)
    assert ack == pool.rpc("agent.deliver", "worker", **args)
    assert pool.wait(rid, "completed")["result"] == delivery
    denied(pool, "agent.tool", "worker", "stale", **read)
    events = pool.archive(rid)["events"]
    assert claim["grant"] not in json.dumps(events)
    kinds = [e["type"] for e in events]
    assert kinds.count("delivery.accepted") == 1 and kinds.count("tool.committed") == 2
    committed = next(
        e["checkpoint"]["round"]
        for e in reversed(events)
        if e["type"] == "tool.committed"
    )
    assert (
        committed["tool_receipts"]["register"] == receipt
        and committed["approvals"]["register"] == approval
    )

    other, new = submit("Cancel this request")
    attempt = request(other, new, "round.input")
    pool.rpc("agent.tool", "worker", **attempt)
    scope = {"request_id": other, "round_id": new["round_id"]}
    approve("subsequent", [{**v, "expected": 2} for v in changes])
    pool.rpc("agent.tool", "worker", **request(other, new, "subsequent"))
    assert inventory()["intake"]["available"] == 0
    pool.rpc("cancel", request_id=other, command_id=uuid.uuid4().hex)
    assert pool.rpc("get", request_id=other)["status"] == "cancelling"
    plan = pool.rpc(
        "agent.review_rollback",
        "compensator",
        request_id=other,
        command_id=uuid.uuid4().hex,
    )
    undo = {
        "request_id": other,
        "command_id": uuid.uuid4().hex,
        "digest": plan["digest"],
    }
    denied(pool, "agent.rollback", "worker", "denied", **undo)
    inverse = pool.rpc("agent.rollback", "compensator", **undo)
    pool.start("control")
    assert pool.rpc("agent.rollback", "compensator", **undo) == inverse
    assert pool.rpc("get", request_id=other)["status"] == "cancelled"
    assert inventory() == {k: {**v, "revision": 4} for k, v in final.items()}
    final = inventory()
    denied(pool, "agent.tool", "worker", "stale", **attempt)
    denied(pool, "agent.tool", "worker", "stale", **request(other, new, "register"))

    stop(b)
    pool.cfg["agents"]["registrar"]["grant_ms"] = 1000
    pool.start("control")
    pool.start("runtime")
    short, lease = submit("Expiry probe")
    time.sleep(1.2)
    denied(
        pool, "agent.tool", "worker", "stale", **request(short, lease, "round.input")
    )
    denied(pool, "agent.tool", "worker", "stale", **request(short, lease, "register"))
    pool.rpc(
        "agent.reconcile",
        "admin",
        request_id=short,
        round_id=lease["round_id"],
        decision="close_without_retry",
        evidence="No model was launched for this expiry probe.",
    )
    assert inventory() == final
    summary = {
        "request_id": rid,
        "model": claim["model"],
        "delivery": delivery,
        "events": kinds,
        "inventory": final,
        "atomic_rollback": True,
        "expired": True,
        "cancelled": True,
        "tool_digest": receipt["result_digest"],
        "approval_digest": approval["digest"],
    }
    (pool.out / "agent.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(
        "Live role, grant, approval, atomic rollback, replay, handoff, cancellation and expiry OK"
    )
