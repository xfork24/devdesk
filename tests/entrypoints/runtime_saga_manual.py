"""Operations an operator's own program carries out, without the signed Saga adapter.

Such an order also always has somebody who can end it, even after its proof was disputed.
"""

import json
import time

from domain_runtime import ROOT, until
from runtime_binding import package
from runtime_saga import pool_sql
from runtime_saga_scenes import main
from runtime_transactions_http import Scene, uid

TRANSFER = {
    "transfer": {
        "target": "local",
        "key_namespace": "register.transfer",
        "currency": "CNY",
    }
}


class Transfer:
    """One approved charge that the operator's program has sent."""

    def __init__(self, pool):
        self.pool, self.actor = pool, Scene(pool.url, pool.cfg)
        order = {
            "order": self.actor.prefix,
            "deadline": int(time.time() * 1000) + 600000,
        }
        self.actor.id = pool.rpc("submit", input=order, request_key=uid())["request_id"]
        [item] = pool.wait(self.actor.id, "blocked")["pending_transactions"]
        self.key = item["key"]
        self.actor.claim()
        self.actor.command(
            "approver",
            "approve",
            key=self.key,
            digest=item["digest"],
            until=order["deadline"],
        )
        self.actor.approved[self.key] = item["digest"]
        self.actor.send("worker", self.key)

    def snapshot(self):
        return self.pool.rpc("get", request_id=self.actor.id)

    def observe(self, receipt):
        evidence = {
            "digest": self.actor.approved[self.key],
            "receipt": receipt,
            "units": 10000,
            "attempt": 1,
            "verdict": "applied",
            "closed": True,
        }
        return self.actor.command(
            "observer", "observe", key=self.key, evidence=evidence
        )

    def resolve(self, action, **detail):
        return self.pool.rpc(
            "resolve",
            "admin",
            request_id=self.actor.id,
            revision=self.snapshot()["revision"],
            action=action,
            reason="checked with the bank",
            command_id=uid(),
            **detail,
        )


def disputed(pool):
    """AT-22, I11: the bank's entry already belongs to an order of another deployment. The order
    stops, an administrator has it undone and leaves the disputed amount to a named person."""
    pool.cfg["arbitration"]["targets"].append("local")
    pool.reset()
    number = uid()
    first = Transfer(pool)
    first.observe(number)
    pool.wait(first.actor.id, "completed")
    pool.reset()
    second = Transfer(pool)
    second.resolve("cancel")
    stopping = second.snapshot()
    assert stopping["status"] == "cancelling"
    assert second.observe(number)["stage"] == "conflict"
    dispute = second.snapshot()
    assert dispute["status"] == "blocked"
    seen = dispute["handling"]
    assert seen["code"] == "posting_disputed" and seen["actions"], seen
    second.resolve("cancel")
    seen = until(lambda: second.snapshot().get("handling"))
    offered = [move["action"] for move in seen["actions"]]
    assert seen["responsible"] and "accept_residual" in offered, seen
    second.resolve(
        "accept_residual",
        items=[{"key": second.key, "units": 10000}],
        responsible="lin",
    )
    second.actor.lease = ""
    second.actor.claim("compensator")
    second.actor.post("compensator", {"op": "finish", "status": "failed"})
    end = second.snapshot()
    assert end["status"] == "failed", end
    [left] = end["settlement"]["items"]
    assert (left["units"], left["disputed"], left["responsible"]) == (
        10000,
        True,
        "lin",
    )
    # The entry stays with the order that proved it first.
    owner = pool_sql(
        pool,
        "SELECT count(*) FROM runtime_record WHERE kind='request' AND body->>'status'='completed' "
        f"AND key='{first.actor.id}'",
    )
    assert owner == "1"
    expected = json.loads((ROOT / "tests/fixtures/parity/expected.json").read_text())
    rule = expected["external_cases"]["disputed_cancel"]
    statuses = [stopping["status"], dispute["status"], end["status"]]
    assert statuses == rule["status"] and left["responsible"] == rule["responsible"]
    return {"statuses": statuses, "settlement": end["settlement"]}


if __name__ == "__main__":
    main(__doc__, "manual", {"disputed": disputed}, change=package, declared=TRANSFER)
