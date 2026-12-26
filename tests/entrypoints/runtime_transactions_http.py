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
        self.tokens = {actor["role"]: token for token, actor in config["tokens"].items()}
        self.params = {k: config[k] for k in ("project_id", "service", "version")}
        self.lease = ""
        self.id = ""
        self.approved = {}
        self.now = int(time.time() * 1000)
        self.prefix = uid()

    def post(self, role, payload, expected_error=None, rpc=False):
        path = "/rpc" if rpc else "/transactions/" + self.id
        headers = {"Content-Type": "application/json", "Authorization": "Bearer " + self.tokens[role]}
        if role in ("worker", "compensator") and self.lease:
            headers["X-Lease"] = self.lease
        req = Request(self.url + path, headers=headers, data=json.dumps(payload).encode())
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
        payload = {"method": "service.submit", "params": dict(self.params, input={}, request_key=uid())}
        self.id = self.post("requester", payload, rpc=True)["request_id"]
        assert self.post("requester", payload, rpc=True)["request_id"] == self.id

    def claim(self, role="worker"):
        self.lease = self.post(role, {"op": "claim"})["lease"]

    def command(self, role, kind, *, cmd_id=None, expected_error=None, **kwargs):
        return self.post(role, {"command_id": cmd_id or uid(), "command": dict(kind=kind, **kwargs)}, expected_error)

    def specification(self, key, action, units=10000, **kwargs):
        payload = {"action": action, "order": self.prefix, "amount": units}
        return dict(key=key, target="local", currency="CNY", units=units, payload=payload,
                    expires_at=self.now + 600000, **kwargs)

    def approve(self, role, spec):
        digest = self.command(role, "plan", spec=spec)["digest"]
        self.approved[spec["key"]] = digest
        self.command("approver", "approve", key=spec["key"], digest=digest, until=self.now + 600000)

    def send(self, role, key):
        attempt = self.command(role, "permit", key=key)["attempt"]
        args = dict(key=key, attempt=attempt, cmd_id=uid())
        dispatch = self.command(role, "dispatch", **args)["dispatch"]
        replay = self.command(role, "dispatch", **args)
        assert replay["replay"] and "dispatch" not in replay
        return dispatch

    def observe(self, db, key, attempt=1):
        proof = target(db, key)
        assert proof["status"] == "applied"
        evidence = dict(digest=self.approved[key], receipt=proof["key"], units=proof["payload"]["amount"], attempt=attempt,
                        verdict="applied", closed=True)
        for _ in range(2):
            result = self.command("observer", "observe", key=key, evidence=evidence)
            assert result["stage"] == "applied"


def exercise(scene, db):
    scene.new()
    scene.claim()
    reserve = scene.prefix + "-R"
    resource = scene.prefix + "-unit"
    debit = scene.prefix + "-P"
    refund = scene.prefix + "-F"
    scene.command("admin", "define", resource=resource, capacity=1)
    scene.command("worker", "reserve", key=reserve, resource=resource, units=1, until=scene.now+600000)
    order = {"order": scene.prefix}
    assert target(db, reserve, dict(order, action="reserve"))["status"] == "applied"
    spec = scene.specification(debit, "charge", hold=reserve)
    scene.command("worker", "plan", spec=spec)
    scene.command("worker", "permit", key=debit, expected_error="approval_required")
    scene.approve("worker", spec)
    assert target(db, scene.prefix + "-A", dict(order, action="approve", amount=10000))["status"] == "applied"

    # Hand off an outstanding, unused permit and reject late use by its owner.
    stage = scene.command("worker", "permit", key=debit)
    old = scene.lease
    scene.post("worker", {"op": "yield"})
    scene.claim()
    assert old != scene.lease
    scene.command("worker", "dispatch", key=debit, attempt=stage["attempt"], expected_error="stale_lease")
    scene.command("worker", "close_permit", key=debit, attempt=stage["attempt"])

    # Lose the reply after durable target commit, then cancel before receiving it.
    command = scene.send("worker", debit)
    target(db, command["key"], command["payload"], "committed")
    scene.post("worker", {"op": "finish", "status": "completed"}, "needs_reconciliation")
    scene.command("requester", "cancel")
    scene.claim("compensator")
    scene.post("compensator", {"op": "finish", "status": "cancelled"}, "needs_reconciliation")
    scene.command("compensator", "release", key=reserve, expected_error="needs_reconciliation")
    scene.observe(db, debit, stage["attempt"]+1)
    scene.approve("compensator", scene.specification(refund, "refund", reverse=debit))

    # No excess refund is admitted, even while the first one lacks a receipt.
    command = scene.send("compensator", refund)
    target(db, command["key"], command["payload"], "committed")
    scene.command("compensator", "plan",
                  spec=scene.specification(refund + "2", "refund", units=1, reverse=debit),
                  expected_error="insufficient_capacity")
    scene.post("compensator", {"op": "yield"})
    scene.claim("compensator")
    scene.observe(db, refund)
    scene.command("compensator", "release", key=reserve)
    assert target(db, scene.prefix + "-L", dict(order, action="release"))["status"] == "applied"
    final = scene.post("compensator", {"op": "finish", "status": "cancelled"})
    assert final["status"] == "cancelled"
    ledger = balances(db)
    verify_reversed(ledger)
    assert ledger["arrivals"] == ledger["effects"] == 5
    return {"request_id": scene.id, "terminal": final["status"], "target": ledger}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", required=True)
    parser.add_argument("--config", required=True, type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    scene = Scene(args.url, json.loads(args.config.read_text()))
    with tempfile.TemporaryDirectory(prefix="transaction-http-") as work:
        result = exercise(scene, Path(work) / "target.db")
    if args.out:
        args.out.mkdir(parents=True, exist_ok=True)
        (args.out / "transactions-http.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))


if __name__ == "__main__":
    main()
