"""Late transaction receipts must not change a timer, an approval or the next step."""

import hashlib
import json
import runpy
import time

from domain_runtime import ROOT, until
from runtime_binding import package
from runtime_transactions_http import Scene, uid
from runtime_upgrade import _refused


def fixture(directory, manifest):
    package(directory, manifest)
    with (directory / "runtime/worker.mjs").open("a") as f:
        f.write("""
const debit = handlers["intake-register.register"];
handlers["intake-register.register"] = (req) => {
  if (!req.state) return debit(req);
  if(req.state.waiting) return {state:{asked:false},effect:{kind:"wait",seconds:3}};
  if(!req.state.asked) return {state:{asked:true},effect:{
    kind:"interaction",role:"reviewer",ttl_seconds:1,actions:["confirm"],schema:{type:"object"},data:{title:"Test"}
  }};
  return {state:null,effect:{kind:"complete",files:[],result:{confirmed:req.receipt.action==="confirm"}}};
};
""")


def boundary(pool):
    path = pool.root / "boundary.zip"
    runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"](
        path, customize=fixture
    )
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    cap = {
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
    pool.cfg.update(
        digest=digest,
        packages={digest: str(path)},
        transaction_targets={"transfer": cap},
    )
    pool.start("control")
    actor = Scene(pool.url, pool.cfg)
    pool.start("runtime")
    pool.start("control")
    deadline = int(time.time() * 1000) + 600000

    def dispatch(client):
        client.id = pool.rpc(
            "submit",
            input={"order": uid(), "deadline": deadline},
            request_key=uid(),
            interaction_mode="interactive",
        )["request_id"]
        rid = client.id
        item = pool.wait(rid, "blocked")["pending_transactions"][0]
        key = item["key"]
        client.claim()
        approval = {
            "cmd_id": uid(),
            "key": key,
            "digest": item["digest"],
            "until": deadline,
        }
        client.command("approver", "approve", **approval)
        client.send("worker", key)
        fact = {
            "attempt": 1,
            "digest": item["digest"],
            "receipt": uid(),
            "units": 10000,
            "closed": True,
            "verdict": "applied",
        }
        return rid, key, fact, approval

    rid, key, fact, approval = dispatch(actor)
    start = time.monotonic()
    actor.command("observer", "observe", key=key, evidence=fact)

    def events():
        return pool.rpc("events", "admin", request_id=rid)

    until(lambda: any(e["type"] == "request.progress" for e in events()))
    # A delayed processing notice after a definitive receipt must be harmless.
    actor.command(
        "observer",
        "observe",
        key=key,
        evidence=dict(fact, receipt=uid(), units=0, closed=False, verdict="processing"),
    )
    first = pool.wait(rid, "waiting_interaction")["interaction"]
    elapsed = time.monotonic() - start
    time.sleep(1.1)

    def confirm(q):
        return pool.rpc(
            "respond",
            "reviewer",
            command_id=uid(),
            request_id=rid,
            interaction_id=q["interaction_id"],
            revision=q["revision"],
            action="confirm",
            answer={},
        )

    print("wait", elapsed, "deadline", first.get("expires_at"), flush=True)
    _refused("stale", lambda: confirm(first))
    assert elapsed >= 2.95 and first.get("expires_at")
    renewed = pool.rpc("get", "reviewer", request_id=rid)["interaction"]
    assert (
        renewed["revision"] > first["revision"]
        and renewed["interaction_id"] != first["interaction_id"]
    )
    late = {
        "cmd_id": uid(),
        "key": key,
        "target": "local",
        "message_id": uid(),
        "evidence": fact,
    }
    consumed = actor.command("observer", "receive", **late)
    assert consumed["stage"] == "applied" and not consumed["pending"]
    assert actor.command("observer", "receive", **late) == dict(consumed, replay=True)
    confirm(renewed)
    assert pool.wait(rid, "completed")["result"] == {"confirmed": True}
    archive = pool.archive(rid)
    assert actor.command("approver", "approve", **approval)["replay"]
    actor.command(
        "approver",
        "approve",
        expected_error="idempotency_conflict",
        **dict(approval, until=deadline - 1),
    )
    conflict = dict(
        late, message_id=uid(), cmd_id=uid(), evidence=dict(fact, receipt=uid())
    )
    assert actor.command("observer", "receive", **conflict)["stage"] == "conflict"
    assert pool.rpc("get", request_id=rid)["tx_discrepancy"]
    assert pool.archive(rid) == archive, "late dispute replaced the sealed archive"
    history = events()
    assert sum(e["type"] == "request.completed" for e in history) == 1
    # The second worker's callback can dispute the first worker's posting,
    # without touching the first request's lease or writing into its snapshot.
    owner = Scene(pool.url, pool.cfg)
    peer = Scene(pool.url, pool.cfg)
    prior, first_key, first_fact, _ = dispatch(owner)
    _, other_key, other_fact, _ = dispatch(peer)
    owner.command("observer", "observe", key=first_key, evidence=first_fact)
    until(
        lambda: any(
            e["type"] == "request.progress"
            for e in pool.rpc("events", "admin", request_id=prior)
        )
    )
    shared_posting = dict(other_fact, receipt=first_fact["receipt"])
    assert (
        peer.command("observer", "observe", key=other_key, evidence=shared_posting)[
            "stage"
        ]
        == "conflict"
    )
    disputed = pool.wait(prior, "blocked")
    assert (
        disputed["error"]["code"] == "needs_reconciliation"
        and disputed["tx_discrepancy"]
    )
    assert not disputed.get("interaction")
    samples = []
    for _ in range(20):
        before = time.monotonic()
        assert pool.rpc("get", request_id=prior)["tx_discrepancy"]
        samples.append(round((time.monotonic() - before) * 1000, 3))
    report = {
        "cross_request_fenced": True,
        "dispute_read_p95_ms": sorted(samples)[18],
        "sealed_revision": archive["events"][-1]["revision"],
        "seconds": elapsed,
        "reissued": True,
        "events": [e["type"] for e in history],
    }
    (pool.out / "boundary.json").write_text(json.dumps(report, indent=2))
    print(report)
