"""Opt-in live business role. Synthetic input and a control-plane tool adapter."""

import hashlib
import json
import os
import runpy
import subprocess
import time
import uuid

from domain_runtime import ROOT
from runtime_pool import stop


def package(pool):
    def configure(package, manifest):
        target = "workflow.step.dispatch"
        manifest["requires"]["rpc"] = sorted({target, *manifest["requires"]["rpc"]})
        if os.environ.get("DEVDESK_TEST_E1"):
            from runtime_agent_provider import declare

            declare(manifest)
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
const privateReview = handlers["intake-register.register"];
handlers["intake-register.register"] = ({input,state,receipt}) => {
  if (!state)
    return {state:{phase:"model"},effect:{kind:"workflow",operation:"review",input}};
  const decision = state.phase === "model" ? receipt.delivery : state.decision;
  const next = privateReview({input,state:state.review,receipt});
  if (next.effect.kind === "complete") {
    if (!next.effect.result.confirmed) throw Error("Private review required");
    next.effect.result = decision;
  }
  return {state:{phase:"review",decision,review:next.state},effect:next.effect};
};
""")

    path = pool.root / "agent.zip"
    runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"](
        path, customize=configure, delegated_review=True
    )
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    pool.cfg.update(digest=digest, packages={digest: str(path)})


Turn = runpy.run_path(str(ROOT / "scripts/domain/agent_bridge.py"))["Turn"]


def classify(turn, data):
    prompt = 'Classify request as register or reject. If title contains registration (case insensitive), choose register. Otherwise choose reject. Respond with JSON only, {"decision":"register"} or {"decision":"reject"}.'
    delivery = turn.ask(prompt, data)
    assert delivery == {"decision": "register"}, str(delivery)[:250]
    return delivery


def denied(pool, method, role, expected, **args):
    try:
        pool.rpc(method, role, **args)
    except AssertionError as error:
        assert expected in str(error), error
        return
    raise AssertionError(f"unexpected tool access by {role}")


def registrar_model():
    image = os.environ.get("DEVDESK_AGENT_OCI")
    return "oci/" + image if image else "zai-coding-cn/glm-5.3-flash"


def exercise(pool, name):
    package(pool)
    agent = "test-registrar"
    model = registrar_model()
    # Without parameters the classification of the model chooses the tool, and nothing else.
    register = {
        "kind": "atomic",
        "description": "Move one item from intake to registered.",
        "parameters": {
            "type": "object",
            "additionalProperties": False,
            "properties": {},
        },
        "resources": ["intake", "registered"],
        "changes": [
            {"resource": "intake", "delta": -1},
            {"resource": "registered", "delta": 1},
        ],
        "max_calls": 1,
    }
    pool.cfg.update(
        internal_services={
            "intake-register.verify": {"version": 1, "relay": ["reviewer"]}
        },
        agents={
            "registrar": {
                "principal": agent,
                "model": model,
                "tools": {"round.input": {"kind": "input"}, "register": register},
            }
        },
        agent_inventory={"intake": 2, "registered": 0},
    )
    if os.environ.get("DEVDESK_TEST_E1"):
        from runtime_agent_provider import configure

        configure(pool, model)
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
            "submit",
            input={"title": title},
            request_key=uuid.uuid4().hex,
            interaction_mode="interactive",
        )
        rid = request["request_id"]
        pool.wait(rid, "waiting_agent")
        claim = pool.rpc("agent.claim", "worker", request_id=rid, command_id="claim-1")
        assert claim["role"] == "registrar"
        assert claim["model"] == model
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
    first = Turn(pool.rpc, rid, claim)
    decision = classify(first, access["result"])
    saved = first.save(json.dumps(decision), {"proposal": decision})
    handoff = first.release(saved)
    assert handoff["turn"] == 2 and handoff["revoked"]
    denied(pool, "agent.tool", "worker", "stale", **read)
    denied(
        pool,
        "agent.claim",
        "worker",
        "needs_reconciliation",
        request_id=rid,
        command_id="claim-1",
    )
    old_grant = claim["grant"]
    # A different process and an empty Pi sandbox resume only a saved context.
    pool.start("control")
    claim = pool.rpc(
        "agent.claim", "worker", request_id=rid, command_id=uuid.uuid4().hex
    )
    assert claim["turn"] == 2 and claim["grant"] != old_grant
    assert claim["round_id"] == scope["round_id"]
    assert claim["context"] == {"proposal": decision}
    assert claim["tools"] == ["round.input"]
    denied(pool, "agent.tool", "worker", "denied", **read)
    second = Turn(pool.rpc, rid, claim)
    resumed = second.call("tool", tool="round.input")
    assert resumed == access
    delivery = classify(second, {**resumed["result"], **claim["context"]})
    second.save(json.dumps(delivery), {"verified": delivery})
    assert delivery == decision
    write = request(rid, claim, delivery["decision"])
    denied(pool, "agent.provision", "worker", "denied", **scope)
    pool.rpc("agent.provision", "admin", **scope)
    original = inventory()
    assert original == {
        "intake": {"available": 2, "revision": 1},
        "registered": {"available": 0, "revision": 1},
    }

    def approve(asked, stock):
        """`stock`: what the approver has to see as the present amounts."""
        args = {**scope, "call": asked["call"]}
        plan = pool.rpc("agent.review_tool", "approver", **args)
        changes = plan["subject"]["changes"]
        assert {c["resource"]: c["before"] for c in changes} == stock
        assert {c["resource"]: c["delta"] for c in changes} == {
            "intake": -1,
            "registered": 1,
        }
        assert plan["subject"]["principal"] == agent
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

    asked = pool.rpc("agent.tool", "worker", **write)
    assert asked["status"] == "awaiting_approval" and inventory() == original
    approval = approve(asked, {"intake": 2, "registered": 0})
    denied(pool, "agent.tool", "worker", "invalid_params", **write, changes=[])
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
    assert ack["turn"] == 2 and ack["reason"] == "spec_satisfied"
    assert len(ack["delivery_ref"]) == 64
    question = pool.wait(rid, "waiting_interaction")["interaction"]
    assert question["role"] == "reviewer" and question["data"] == access["result"]
    pool.rpc(
        "respond",
        "reviewer",
        request_id=rid,
        action="confirm",
        answer={},
        command_id=uuid.uuid4().hex,
        interaction_id=question["interaction_id"],
        revision=question["revision"],
    )
    assert pool.wait(rid, "completed")["result"] == delivery
    denied(pool, "agent.tool", "worker", "stale", **read)
    events = pool.archive(rid)["events"]
    assert claim["grant"] not in json.dumps(events) and old_grant not in json.dumps(
        events
    )
    discussion = events[-1]["checkpoint"]["round"]["discussion"]
    assert [d["turn"] for d in discussion] == [1, 2]
    assert all(d["actor"] == agent for d in discussion)
    kinds = [e["type"] for e in events]
    assert kinds.count("child.adopted") == kinds.count("child.completed") == 1
    assert kinds.count("delivery.accepted") == 1 and kinds.count("tool.committed") == 2
    committed = next(
        e["checkpoint"]["round"]
        for e in reversed(events)
        if e["type"] == "tool.committed"
    )
    [call] = committed["calls"].values()
    assert call["receipt"] == receipt and call["approval"] == approval

    rejected, bad = submit("Reject malformed Delivery")
    bad_ack = pool.rpc(
        "agent.deliver",
        "worker",
        request_id=rejected,
        grant=bad["grant"],
        command_id=uuid.uuid4().hex,
        delivery={},
    )
    assert not bad_ack["accepted"] and bad_ack["reason"] == "spec_mismatch"
    assert pool.rpc("get", request_id=rejected)["status"] == "failed"
    other, new = submit("Cancel this request")
    attempt = request(other, new, "round.input")
    pool.rpc("agent.tool", "worker", **attempt)
    scope = {"request_id": other, "round_id": new["round_id"]}
    asked = pool.rpc("agent.tool", "worker", **request(other, new, "register"))
    approve(asked, {"intake": 1, "registered": 1})
    pool.rpc("agent.tool", "worker", **request(other, new, "register"))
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
    suspended, resume = submit("Interrupted after a saved turn")
    saved_turn = Turn(pool.rpc, suspended, resume).save("Saved", {"fact": "checked"})
    short, lease = submit("Expiry probe")
    time.sleep(1.2)
    resumed_turn = pool.rpc(
        "agent.reconcile",
        "admin",
        request_id=suspended,
        round_id=resume["round_id"],
        decision="resume_checkpoint",
        evidence="No paid inference was sent after the last checkpoint.",
        **saved_turn,
    )
    assert resumed_turn["revoked"] and resumed_turn["turn"] == 2
    recovered = pool.rpc(
        "agent.claim", "worker", request_id=suspended, command_id="claim-2"
    )
    assert recovered["context"] == {"fact": "checked"} and recovered["turn"] == 2
    pool.rpc("cancel", request_id=suspended, command_id=uuid.uuid4().hex)
    denied(
        pool,
        "agent.claim",
        "worker",
        "needs_reconciliation",
        request_id=short,
        command_id=uuid.uuid4().hex,
    )
    denied(
        pool,
        "agent.reconcile",
        "admin",
        "needs_reconciliation",
        request_id=short,
        round_id=lease["round_id"],
        decision="resume_checkpoint",
        turn=1,
        evidence="No persisted context.",
    )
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
        "turns": len(discussion),
        "delivery_ref": ack["delivery_ref"],
        "rejection": bad_ack["reason"],
        "handoff": handoff,
        "expired_checkpoint_recovered": resumed_turn["turn"],
        "inventory": final,
        "atomic_rollback": True,
        "expired": True,
        "cancelled": True,
        "tool_digest": receipt["result_digest"],
        "approval_digest": approval["digest"],
    }
    if os.environ.get("DEVDESK_TEST_E1"):
        from runtime_agent_provider import accounting

        summary["costs"] = accounting(name, rid)
        # Both cancellations retain their charge, neither can leak capacity.
        sql = """SELECT (SELECT count(*) FROM runtime_record WHERE kind='agent_cost'
                AND body->>'reason'='stopped_unconfirmed'
                AND body#>>'{reservation,charge}'='4'),
                (SELECT body->'slots' FROM runtime_record WHERE kind='agent_budget' AND key='registrar')"""
        stopped = subprocess.check_output(
            ["docker", "exec", name, "psql", "-U", "postgres", "-Atq", "-c", sql],
            text=True,
        ).strip()
        assert stopped == "2|{}", stopped
        summary["stopped_charges"] = 2
    (pool.out / "agent.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(
        ("Isolated OCI" if os.environ.get("DEVDESK_AGENT_OCI") else "Live")
        + " role, grant, approval, atomic rollback, replay, handoff, cancellation and expiry OK"
    )
