"""A real packaged L2 action suspends, survives lost egress response, then resumes."""

import hashlib
import json
import runpy
import time

from domain_runtime import ROOT, until
from runtime_pool import stop
from runtime_transactions import balances, target
from runtime_transactions_http import Scene, uid


def package(directory, manifest):
    service = manifest["services"][0]
    service["transactions"] = {
        "transfer": {
            "target": "local",
            "currency": "CNY",
            "key_namespace": "register.transfer",
            "mode": "compensatable",
            "max_attempts": 3,
            "batch": "single",
            "business_key": {"input_pointer": "/order", "payload_pointer": "/order"},
            "compensation": {
                "copy_fields": ["order"],
                "units_field": "amount",
                "payload_schema": {
                    "type": "object",
                    "required": ["order", "amount", "action"],
                    "properties": {
                        "action": {"const": "refund"},
                        "amount": {"type": "integer", "minimum": 1},
                        "order": {"type": "string"},
                    },
                    "additionalProperties": False,
                },
            },
            "payload_schema": {
                "type": "object",
                "required": ["order", "amount", "action"],
                "properties": {
                    "action": {"const": "charge"},
                    "amount": {"const": 10000},
                    "order": {"type": "string"},
                },
                "additionalProperties": False,
            },
        }
    }
    service["input_schema"] = {
        "type": "object",
        "required": ["order", "deadline"],
        "properties": {"order": {"type": "string"}, "deadline": {"type": "integer"}},
    }
    with (directory / "runtime/worker.mjs").open("a") as f:
        f.write("""
handlers["intake-register.register"] = ({input,state,receipt}) => {
  if (!state) return {state:{waiting:true},effect:{
    kind:"transaction",operation:"transfer",key:input.order,units:10000,
    expires_at:input.deadline,payload:{action:"charge",amount:10000,order:input.order}
  }};
  if(receipt?.items?.length!==1 || receipt.items[0].units!==10000) throw Error("missing receipt");
  return {state:{done:true},effect:{kind:"complete",files:[],result:{confirmed:true,order:input.order}}};
};
""")


def transfer(pool):
    path = pool.root / "transaction.zip"
    runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"](
        path, customize=package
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
    node = pool.start("runtime")
    order = actor.prefix
    data = {"order": order, "deadline": int(time.time() * 1000) + 600000}
    key = uid()
    first = pool.rpc("submit", input=data, request_key=key)
    actor.id = first["request_id"]
    state = pool.wait(actor.id, "blocked")
    stop(node)
    item = state["pending_transactions"][0]
    op = item["key"]
    assert "policy" not in item
    db = pool.root / "target.sqlite"
    assert (
        target(db, uid(), {"order": order, "action": "reserve"})["status"] == "applied"
    )
    assert (
        target(db, uid(), {"order": order, "action": "approve", "amount": 10000})[
            "status"
        ]
        == "applied"
    )
    actor.claim()
    actor.command(
        "worker",
        "plan",
        spec=actor.specification(uid(), "charge"),
        expected_error="denied",
    )
    actor.command("worker", "permit", key=op, expected_error="approval_required")
    actor.post(
        "approver",
        {
            "jsonrpc": "2.0",
            "id": "approve",
            "method": "service.transaction",
            "params": {
                "request_id": actor.id,
                "action": {
                    "command_id": uid(),
                    "command": {
                        "kind": "approve",
                        "key": op,
                        "digest": item["digest"],
                        "until": data["deadline"],
                    },
                },
            },
        },
        rpc=True,
    )
    actor.approved[op] = item["digest"]
    out = actor.send("worker", op)
    target(db, out["key"], out["payload"], "committed")
    actor.post("worker", {"op": "yield"})
    pool.start("control")
    actor.url = pool.url
    actor.claim()
    actor.command("worker", "permit", key=op, expected_error="needs_reconciliation")
    actor.observe(db, op)
    pool.start("runtime")
    result = pool.wait(actor.id, "completed")
    assert result["result"] == {"confirmed": True, "order": order}
    assert first == pool.rpc("submit", input=data, request_key=key)
    second = pool.rpc("submit", input=data, request_key=uid())

    def duplicate():
        r = pool.rpc("get", request_id=second["request_id"])
        return r if r["status"] == "failed" else None

    assert until(duplicate)["error"]["code"] == "idempotency_conflict"
    assert balances(db)["transfers"] == [(10000,)]
    report = {
        "digest": digest,
        "request": actor.id,
        "effect": op,
        "duplicate_rejected": True,
        "charges": len(balances(db)["transfers"]),
        "restored": result["status"],
    }
    (pool.out / "binding.json").write_text(json.dumps(report, indent=2))
    print(report)
    from runtime_binding_batch import independent

    independent(pool)
