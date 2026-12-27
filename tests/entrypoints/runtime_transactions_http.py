"""Crash/reconciliation acceptance for an isolated transaction_only Control.

Requires a test token per role. The local target stores its own durable
history. No credentials, production URLs or customer materials are sent
to the target or copied to the evidence file.
"""

import argparse
import ipaddress
import json
import tempfile
import time
import uuid
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urlparse
from urllib.request import Request, urlopen

from runtime_transactions import balances, target, verify_reversed


def uid():
    return uuid.uuid4().hex


class Scene:
    def __init__(self, url, config):
        host = urlparse(url).hostname
        assert host == "localhost" or ipaddress.ip_address(host).is_loopback
        self.url = url.rstrip("/")
        self.tokens = {
            actor["role"]: token for token, actor in config["tokens"].items()
        }
        self.params = {k: config[k] for k in ("project_id", "service", "version")}
        self.lease = ""
        self.id = ""
        self.approved = {}
        self.now = int(time.time() * 1000)
        self.prefix = uid()

    def post(self, role, payload, expected_error=None, rpc=False):
        path = "/rpc" if rpc else "/transactions/" + self.id
        headers = {
            "Content-Type": "application/json",
            "Authorization": "Bearer " + self.tokens[role],
        }
        if role in ("worker", "compensator") and self.lease:
            headers["X-Lease"] = self.lease
        req = Request(
            self.url + path, headers=headers, data=json.dumps(payload).encode()
        )
        try:
            with urlopen(req, timeout=20) as response:
                reply = json.load(response)
        except HTTPError as error:
            reply = json.loads(error.read())
            if not expected_error:
                raise AssertionError((role, path, error.code, reply)) from error
        if expected_error:
            assert expected_error in json.dumps(reply), (expected_error, reply)
            return
        assert "error" not in reply, reply
        return reply.get("result", reply)

    def new(self):
        payload = {
            "method": "service.submit",
            "params": dict(self.params, input={}, request_key=uid()),
        }
        self.id = self.post("requester", payload, rpc=True)["request_id"]
        assert self.post("requester", payload, rpc=True)["request_id"] == self.id

    def claim(self, role="worker"):
        self.lease = self.post(role, {"op": "claim"})["lease"]

    def command(self, role, kind, *, cmd_id=None, expected_error=None, **kwargs):
        return self.post(
            role,
            {"command_id": cmd_id or uid(), "command": dict(kind=kind, **kwargs)},
            expected_error,
        )

    def specification(self, key, action, units=10000, **kwargs):
        payload = {"action": action, "order": self.prefix, "amount": units}
        return dict(
            key=key,
            target="local",
            currency="CNY",
            units=units,
            payload=payload,
            expires_at=self.now + 600000,
            **kwargs,
        )

    def approve(self, role, spec):
        digest = self.command(role, "plan", spec=spec)["digest"]
        self.approved[spec["key"]] = digest
        self.command(
            "approver",
            "approve",
            key=spec["key"],
            digest=digest,
            until=self.now + 600000,
        )

    def send(self, role, key):
        attempt = self.command(role, "permit", key=key)["attempt"]
        args = {"key": key, "attempt": attempt, "cmd_id": uid()}
        dispatch = self.command(role, "dispatch", **args)["dispatch"]
        replay = self.command(role, "dispatch", **args)
        assert replay["replay"] and "dispatch" not in replay
        return dispatch

    def observe(self, db, key, attempt=1):
        proof = target(db, key)
        assert proof["status"] == "applied"
        evidence = {
            "digest": self.approved[key],
            "receipt": proof["key"],
            "units": proof["payload"]["amount"],
            "attempt": attempt,
            "verdict": "applied",
            "closed": True,
        }
        for _ in range(2):
            result = self.command("observer", "observe", key=key, evidence=evidence)
            assert result["stage"] == "applied"


def recoveries(scene):
    """Resume a persisted, synthetic provider callback on the other control."""
    scene.new()
    scene.claim()
    key = uid()
    scene.approve("worker", scene.specification(key, "charge", result_required=True))
    scene.send("worker", key)
    evidence = {
        "digest": scene.approved[key],
        "attempt": 1,
        "verdict": "applied",
        "receipt": uid(),
        "units": 10000,
        "closed": True,
    }
    args = {"key": key, "target": "local", "message_id": uid(), "evidence": evidence}
    entry = scene.command("observer", "receive", **args)
    assert entry["pending"]
    scene.post("worker", {"op": "yield"})
    if scene.peer:
        scene.url, scene.peer = scene.peer, scene.url
    scene.claim()
    assert entry == scene.command("observer", "receive", **args)
    finish = {"op": "finish", "status": "completed"}
    scene.post("worker", finish, "needs_reconciliation")
    consume = {"key": key, "envelope": entry["envelope"]}
    scene.command(
        "worker", "consume", **consume, revision=0, expected_error="revision_conflict"
    )
    scene.command("worker", "consume", **consume, revision=entry["revision"])
    scene.post("worker", finish, "needs_reconciliation")

    def audit():
        return scene.command("observer", "audit", key=key)["audit"]

    state = audit()
    assert not state["result_ready"] and state["confirmed"] == 10000
    probe = {"key": key, "revision": state["revision"], "cmd_id": uid()}
    assert scene.command("observer", "probe", **probe)["probe"]["attempt"] == 1
    assert "probe" not in scene.command("observer", "probe", **probe)
    scene.command(
        "observer",
        "reconcile",
        key=key,
        revision=audit()["revision"],
        ticket=uid(),
        evidence=dict(evidence, result_digest="ab" * 32),
    )
    scene.post("worker", finish)
    assert audit()["result_ready"]
    scene.command(
        "observer",
        "receive",
        **dict(args, message_id=uid(), evidence=dict(evidence, units=1)),
    )
    discrepancy = audit()
    assert discrepancy["stage"] == "conflict"
    ticket = uid()
    scene.command(
        "admin",
        "correction",
        key=key,
        revision=discrepancy["revision"],
        ticket=ticket,
        assignee="ops",
    )
    assert audit()["correction"]["ticket"] == ticket
    scene.command("worker", "permit", key=key, expected_error="stale_lease")
    original = scene.id
    scene.new()
    scene.claim()
    scene.command("worker", "abort", reason="invalid_output")
    scene.claim("compensator")
    scene.post("compensator", {"op": "finish", "status": "cancelled"}, "denied")
    scene.post("compensator", {"op": "finish", "status": "failed"})
    return {
        "request_id": original,
        "consumed_across_controls": bool(scene.peer),
        "result_recovered": True,
        "late_conflict": ticket,
        "failed_after_abort": True,
    }


def exercise(scene, db):
    scene.new()
    scene.claim()
    reserve = scene.prefix + "-R"
    resource = scene.prefix + "-unit"
    debit = scene.prefix + "-P"
    refund = scene.prefix + "-F"
    scene.command("admin", "define", resource=resource, capacity=1)
    scene.command(
        "worker",
        "reserve",
        key=reserve,
        resource=resource,
        units=1,
        until=scene.now + 600000,
    )
    order = {"order": scene.prefix}
    assert target(db, reserve, dict(order, action="reserve"))["status"] == "applied"
    spec = scene.specification(debit, "charge", hold=reserve)
    scene.command("worker", "plan", spec=spec)
    scene.command("worker", "permit", key=debit, expected_error="approval_required")
    scene.approve("worker", spec)
    assert (
        target(db, scene.prefix + "-A", dict(order, action="approve", amount=10000))[
            "status"
        ]
        == "applied"
    )

    # Hand off an outstanding, unused permit and reject late use by its owner.
    stage = scene.command("worker", "permit", key=debit)
    old = scene.lease
    scene.post("worker", {"op": "yield"})
    if scene.peer:
        scene.url, scene.peer = scene.peer, scene.url
    scene.claim()
    assert old != scene.lease
    scene.command(
        "worker",
        "dispatch",
        key=debit,
        attempt=stage["attempt"],
        expected_error="stale_lease",
    )
    scene.command("worker", "close_permit", key=debit, attempt=stage["attempt"])

    # Lose the reply after durable target commit, then cancel before receiving it.
    command = scene.send("worker", debit)
    target(db, command["key"], command["payload"], "committed")
    scene.post(
        "worker", {"op": "finish", "status": "completed"}, "needs_reconciliation"
    )
    scene.command("requester", "cancel")
    scene.claim("compensator")
    scene.post(
        "compensator", {"op": "finish", "status": "cancelled"}, "needs_reconciliation"
    )
    scene.command(
        "compensator", "release", key=reserve, expected_error="needs_reconciliation"
    )
    scene.observe(db, debit, stage["attempt"] + 1)
    scene.approve("compensator", scene.specification(refund, "refund", reverse=debit))

    # No excess refund is admitted, even while the first one lacks a receipt.
    command = scene.send("compensator", refund)
    target(db, command["key"], command["payload"], "committed")
    scene.command(
        "compensator",
        "plan",
        spec=scene.specification(refund + "2", "refund", units=1, reverse=debit),
        expected_error="insufficient_capacity",
    )
    scene.post("compensator", {"op": "yield"})
    scene.claim("compensator")
    scene.observe(db, refund)
    scene.command("compensator", "release", key=reserve)
    assert (
        target(db, scene.prefix + "-L", dict(order, action="release"))["status"]
        == "applied"
    )
    final = scene.post("compensator", {"op": "finish", "status": "cancelled"})
    assert final["status"] == "cancelled"
    ledger = balances(db)
    verify_reversed(ledger)
    assert ledger["arrivals"] == ledger["effects"] == 5
    original = scene.id
    result = scene.command("requester", "assessment")
    assert result["holds_clear"] and result["stopped"]
    assert {i["key"]: i["state"] for i in result["actions"]} == {
        debit: "reversed",
        refund: "compensated_amount",
    }
    # A refusal must stop even a live worker. Replaying the refusal is safe.
    scene.new()
    scene.claim()
    hold, rejected = uid(), uid()
    scene.command(
        "worker",
        "reserve",
        key=hold,
        resource=resource,
        units=1,
        until=scene.now + 600000,
    )
    pending = scene.command(
        "worker", "plan", spec=scene.specification(rejected, "charge", hold=hold)
    )
    refusal = {
        "cmd_id": uid(),
        "key": rejected,
        "attempt": 0,
        "reason": "limit_exceeded",
    }
    scene.command(
        "approver",
        "reject",
        digest="0" * 64,
        **refusal,
        expected_error="revision_conflict",
    )
    refusal["digest"] = pending["digest"]
    assert scene.command("approver", "reject", **refusal)["stopped"]
    assert scene.command("approver", "reject", **refusal)["replay"]
    scene.command("worker", "permit", key=rejected, expected_error="denied")
    state = scene.command("requester", "assessment")
    assert state["actions"][0]["state"] == "rejected" and not state["holds_clear"]
    scene.claim("compensator")
    scene.post(
        "compensator", {"op": "finish", "status": "cancelled"}, "needs_reconciliation"
    )
    once = scene.command("compensator", "release", key=hold)
    assert once == scene.command("compensator", "release", key=hold)
    scene.post("compensator", {"op": "finish", "status": "cancelled"})
    assert scene.command("requester", "assessment")["holds_clear"]
    # An approval valid at permit creation is not enough to authorize sending.
    scene.new()
    scene.claim()
    probe = uid()
    scene.approve("worker", scene.specification(probe, "charge"))
    unused = scene.command("worker", "permit", key=probe)["attempt"]
    scene.post(
        "admin",
        {
            "method": "service.access.revoke",
            "params": dict(
                scene.params,
                principal="approver",
                role="approver",
                expected_epoch=1,
                command_id=uid(),
            ),
        },
        rpc=True,
    )
    if scene.peer:
        scene.url = scene.peer
    scene.command(
        "worker",
        "dispatch",
        key=probe,
        attempt=unused,
        expected_error="approval_revoked",
    )
    scene.command("requester", "cancel")
    scene.claim("compensator")
    scene.post("compensator", {"op": "finish", "status": "cancelled"})
    assert balances(db) == ledger
    return {
        "request_id": original,
        "terminal": final["status"],
        "target": ledger,
        "revoked_egress_blocked": True,
        "refusal_fenced_and_released": True,
    }


def races(scene, peer):
    import threading
    from concurrent.futures import ThreadPoolExecutor

    # One clock: either of them may approve the specification that `scene` writes.
    peer.now = scene.now
    clients = [scene, peer]

    def pair(operation):
        barrier = threading.Barrier(2)

        def call(i):
            barrier.wait(5)
            return operation(clients[i], i)

        with ThreadPoolExecutor(2) as workers:
            return list(workers.map(call, [0, 1]))

    def race(operation, code):
        def attempt(item, i):
            try:
                operation(item, i)
                return True
            except AssertionError as e:
                assert code in str(e), e
                return False

        result = pair(attempt)
        assert result.count(True) == 1, result
        return result.index(True)

    payload = {
        "method": "service.submit",
        "params": dict(scene.params, input={}, request_key=uid()),
    }
    receipts = pair(lambda c, i: c.post("requester", payload, rpc=True))
    assert receipts[0] == receipts[1]
    scene.id = receipts[0]["request_id"]
    peer.new()
    for c in clients:
        c.claim()
    resource = uid()
    scene.command("admin", "define", resource=resource, capacity=1)
    holds = [uid(), uid()]
    stock = race(
        lambda c, i: c.command(
            "worker",
            "reserve",
            key=holds[i],
            resource=resource,
            units=1,
            until=c.now + 600000,
        ),
        "insufficient_capacity",
    )
    key = uid()
    spec = scene.specification(key, "charge")
    winner = race(
        lambda c, i: c.command("worker", "plan", spec=spec), "idempotency_conflict"
    )
    owner = clients[winner]
    owner.command(
        "worker",
        "plan",
        spec={**spec, "units": 2},
        expected_error="idempotency_conflict",
    )
    owner.approve("worker", spec)
    attempt = owner.command("worker", "permit", key=key)["attempt"]
    copies = []
    import copy

    for node in clients:
        duplicate = copy.copy(owner)
        duplicate.url = node.url
        copies.append(duplicate)
    command_id = uid()
    sends = pair(
        lambda c, i: copies[i].command(
            "worker", "dispatch", key=key, attempt=attempt, cmd_id=command_id
        )
    )
    assert sum(1 for s in sends if "dispatch" in s) == 1
    assert sum(1 for s in sends if s.get("replay")) == 1
    # The test egress has intentionally consumed the dispatch without sending.
    # Register a sealed negative result before cancelling and releasing stock.
    owner.command(
        "observer",
        "observe",
        key=key,
        evidence={
            "digest": owner.approved[key],
            "receipt": uid(),
            "attempt": attempt,
            "verdict": "not_applied",
            "closed": True,
        },
    )
    for i, c in enumerate(clients):
        c.command("requester", "cancel")
        c.claim("compensator")
        if i == stock:
            c.command("compensator", "release", key=holds[i])
        c.post("compensator", {"op": "finish", "status": "cancelled"})
    return {
        "requests": 2,
        "admitted_holds": 1,
        "accepted_plans": 1,
        "dispatches": 1,
        "replays": 1,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", required=True)
    parser.add_argument("--peer")
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    scene = Scene(args.url, json.loads(args.config.read_text()))
    scene.peer = (
        Scene(args.peer, json.loads(args.config.read_text())).url if args.peer else None
    )
    race_result = (
        races(scene, Scene(args.peer, json.loads(args.config.read_text())))
        if args.peer
        else None
    )
    recovered = recoveries(scene)
    with tempfile.TemporaryDirectory(prefix="transaction-http-") as work:
        result = exercise(scene, Path(work) / "target.db")
    result["recovery"] = recovered
    result["races"] = race_result
    if args.out:
        args.out.mkdir(parents=True, exist_ok=True)
        (args.out / "transactions-http.json").write_text(
            json.dumps(result, indent=2) + "\n"
        )
    print(json.dumps(result))


if __name__ == "__main__":
    main()
