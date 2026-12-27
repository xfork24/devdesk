"""A declared independent batch owns each effect through recovery and undo."""

import copy
import hashlib
import json
import runpy
import time

from domain_runtime import ROOT, until
from runtime_pool import stop
from runtime_transactions import balances, target
from runtime_transactions_http import Scene, uid


def _batch(directory, manifest):
    from runtime_binding import package

    package(directory, manifest)
    service = manifest["services"][0]
    service["transactions"]["transfer"]["batch"] = "independent"
    service["transactions"]["transfer"]["business_key"]["input_pointer"] = "/orders"
    service["input_schema"] = {
        "type": "object",
        "required": ["orders", "deadline", "fail_after"],
        "properties": {
            "orders": {"type": "array", "items": {"type": "string"}},
            "deadline": {"type": "integer"},
            "fail_after": {"type": "boolean"},
        },
    }
    with (directory / "runtime/worker.mjs").open("a") as f:
        f.write("""
handlers["intake-register.register"] = ({input,state,receipt}) => {
  if (!state) return {state:{waiting:true},effect:{
    kind:"transaction",operation:"transfer",items:input.orders.map(order=>({
      key:order==="rewrite"?"another":order,units:10000,expires_at:input.deadline,
      payload:{action:"charge",amount:10000,order:order==="retarget"?"another":order}
    }))
  }};
  if(receipt?.items?.length!==input.orders.length ||
     receipt.items.some(i=>i.units!==10000 || !i.receipt)) throw Error("incomplete batch");
  if (input.fail_after) throw Error("after settlement");
  return {state:{done:true},effect:{kind:"complete",files:[],result:{proofs:receipt.items.map(i=>i.key)}}};
};
""")


def _submit(pool, orders, fail=False):
    return pool.rpc(
        "submit",
        input={
            "orders": orders,
            "deadline": int(time.time() * 1000) + 600000,
            "fail_after": fail,
        },
        request_key=uid(),
    )["request_id"]


def _start(pool, orders, fail=False):
    actor = Scene(pool.url, pool.cfg)
    actor.id = _submit(pool, orders, fail)
    batch = pool.wait(actor.id, "blocked")["pending_transactions"]
    assert len(batch) == len(orders)
    actor.claim()
    for item in batch:
        key = item["key"]
        actor.command(
            "approver",
            "approve",
            key=key,
            digest=item["digest"],
            until=actor.now + 600000,
        )
        actor.approved[key] = item["digest"]
    return actor, [i["key"] for i in batch]


def _send(pool, actor, key, order, pause=""):
    db = pool.root / (order + ".db")
    if not db.exists():
        for action in ("reserve", "approve"):
            payload = {"action": action, "order": order}
            if action == "approve":
                payload["amount"] = 10000
            assert target(db, uid(), payload)["status"] == "applied"
    cmd = actor.send("worker", key)
    assert cmd["payload"]["order"] == order
    target(db, key, cmd["payload"], pause)
    return db


def _negative(actor, key, retry):
    proof = {
        "attempt": 1,
        "receipt": uid(),
        "digest": actor.approved[key],
        "closed": True,
        "verdict": "not_applied" if retry else "rejected",
    }
    return actor.command("observer", "observe", key=key, evidence=proof)


def _refundable(actor, order, key, amount):
    actor.prefix = order
    return actor.specification(uid(), "refund", units=amount, reverse=key)


def _refund(actor, db, spec, lose=False, incompatible=None):
    actor.approve("compensator", spec)
    key = spec["key"]
    if incompatible:
        incompatible.command(
            "compensator", "permit", key=key, expected_error="binding_changed"
        )
        incompatible.command(
            "compensator",
            "dispatch",
            key=key,
            attempt=1,
            expected_error="binding_changed",
        )
    cmd = actor.send("compensator", key)
    assert cmd["reverse"] == spec["reverse"]
    target(db, key, cmd["payload"], "committed" if lose else "")
    if lose:
        actor.post("compensator", {"op": "yield"})
        actor.claim("compensator")
        actor.command(
            "compensator", "permit", key=key, expected_error="needs_reconciliation"
        )
    actor.observe(db, key)


def _resume(pool, orders):
    actor, (a, b, c) = _start(pool, orders)
    first = _send(pool, actor, a, orders[0])
    actor.observe(first, a)
    revision = pool.rpc("get", request_id=actor.id)["revision"]
    actor.observe(first, a)
    assert pool.rpc("get", request_id=actor.id)["revision"] == revision
    second = _send(pool, actor, b, orders[1], "before_commit")
    assert target(second, b) == {"status": "unknown"}
    # This target process has been killed inside its uncommitted transaction.
    # Only a sealed observer statement after that barrier allows another send.
    assert _negative(actor, b, True)["stage"] == "retryable"
    third = _send(pool, actor, c, orders[2], "committed")
    actor.post("worker", {"op": "yield"})
    pool.start("control")
    actor.url = pool.url
    actor.claim()
    for key in (c, a):
        actor.command(
            "worker", "permit", key=key, expected_error="needs_reconciliation"
        )
    time.sleep(0.25)
    _send(pool, actor, b, orders[1])
    actor.observe(second, b, attempt=2)
    assert pool.rpc("get", request_id=actor.id)["status"] == "blocked"
    actor.observe(third, c)
    result = pool.wait(actor.id, "completed")
    assert result["result"]["proofs"] == [a, b, c]
    counts = [balances(db) for db in [first, second, third]]
    assert [x["arrivals"] for x in counts] == [3, 4, 3]
    assert all(x["transfers"] == [(10000,)] for x in counts)
    return [x["arrivals"] - 2 for x in counts]


def _cancel(pool):
    orders = [uid() for _ in range(3)]
    actor, (a, b, c) = _start(pool, orders)
    first = _send(pool, actor, a, orders[0])
    actor.observe(first, a)
    actor.send("worker", b)
    assert _negative(actor, b, False)["stage"] == "closed"
    third = _send(pool, actor, c, orders[2], "committed")
    args = {"request_id": actor.id, "command_id": uid()}
    assert pool.rpc("cancel", **args) == pool.rpc("cancel", **args)
    actor.claim("compensator")
    finish = {"op": "finish", "status": "cancelled"}
    actor.post("compensator", finish, "needs_reconciliation")
    actor.command(
        "compensator",
        "plan",
        spec=_refundable(actor, orders[2], c, 10000),
        expected_error="blocked",
    )
    actor.observe(third, c)
    # A replica with a different target budget cannot authorize a reversal.
    incompatible = copy.copy(pool)
    changed = dict(pool.cfg["transaction_targets"]["transfer"], max_units=50000)
    incompatible.cfg = dict(pool.cfg, transaction_targets={"transfer": changed})
    other = copy.copy(actor)
    bad = incompatible.start("control")
    other.url = incompatible.url
    partial = _refundable(actor, orders[0], a, 4000)
    other.command("compensator", "plan", spec=partial, expected_error="binding_changed")
    actor.command(
        "compensator",
        "plan",
        spec=dict(partial, max_attempts=6),
        expected_error="retry_limit",
    )
    for mutation, expected in [
        ({"action": "charge"}, "invalid_compensation"),
        ({"order": orders[2]}, "transaction_mismatch"),
        ({"amount": 4001}, "transaction_mismatch"),
    ]:
        forged = dict(partial, payload=dict(partial["payload"], **mutation))
        actor.command("compensator", "plan", spec=forged, expected_error=expected)
    actor.command(
        "compensator",
        "plan",
        spec=dict(partial, idempotency_until=actor.now + 10000000),
        expected_error="idempotency_window",
    )
    _refund(actor, first, partial, lose=True, incompatible=other)
    stop(bad)
    actor.post("compensator", finish, "needs_reconciliation")
    actor.command(
        "compensator",
        "plan",
        spec=_refundable(actor, orders[0], a, 6001),
        expected_error="insufficient_capacity",
    )
    _refund(actor, third, _refundable(actor, orders[2], c, 10000))
    _refund(actor, first, _refundable(actor, orders[0], a, 6000))
    assert actor.post("compensator", finish)["status"] == "cancelled"
    summary = actor.command("requester", "assessment")
    states = {i["key"]: i["state"] for i in summary["actions"]}
    assert [states[k] for k in [a, b, c]] == ["reversed", "closed", "reversed"]
    assert balances(first)["transfers"] == [(10000,), (-4000,), (-6000,)]
    assert balances(third)["transfers"] == [(10000,), (-10000,)]
    return [states[k] for k in [a, b, c]]


def _failed(pool):
    order = uid()
    actor, (a,) = _start(pool, [order], fail=True)
    db = _send(pool, actor, a, order)
    actor.observe(db, a)
    pool.wait(actor.id, "cancelling")
    actor.claim("compensator")
    _refund(actor, db, _refundable(actor, order, a, 10000))
    end = actor.post("compensator", {"op": "finish", "status": "failed"})
    assert balances(db)["transfers"] == [(10000,), (-10000,)]
    return end["status"]


def independent(parent):
    pool = copy.copy(parent)
    path = pool.root / "transaction-batch.zip"
    runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"](
        path, customize=_batch
    )
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    cap = dict(
        pool.cfg["transaction_targets"]["transfer"],
        max_units=30000,
        idempotency_window_ms=900000,
    )
    pool.cfg = dict(
        pool.cfg,
        digest=digest,
        namespace=uid(),
        packages={digest: str(path)},
        transaction_targets={"transfer": cap},
    )
    pool.fresh = True
    pool.start("control")
    pool.start("runtime")
    orders = [uid() for _ in range(3)]
    for bad, code in [
        ([orders[0]] * 2, "duplicate_item"),
        ([orders[0], "rewrite"], "business_key_mismatch"),
        ([orders[0], "retarget"], "business_key_mismatch"),
        ([*orders, uid()], "target_limit"),
    ]:
        rid = _submit(pool, bad)
        state = until(lambda rid=rid: _failure(pool, rid))
        assert state["error"]["code"] == code, state
    # Reuse all input identities: a rejected batch must reserve no operation.
    report = {
        "invalid_batches": 4,
        "attempts": _resume(pool, orders),
        "cancelled": _cancel(pool),
        "failure_after_wake": _failed(pool),
    }
    (pool.out / "binding-batch.json").write_text(json.dumps(report, indent=2))
    print(report)


def _failure(pool, rid):
    state = pool.rpc("get", request_id=rid)
    return state if state["status"] == "failed" else None
