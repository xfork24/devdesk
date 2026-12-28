"""AK-06 and every other way a request stops or ends: which states it goes through."""

import json
import os
import time
import uuid
from pathlib import Path

from domain_runtime import until
from domain_services import Client, External, activate, grants, start, stop, wait
from runtime_pool import crash
from runtime_release import _sign
from runtime_scenes import customize, main, scene
from runtime_transactions_http import Scene as Actor

CURRENCY = "piece"
TARGET = "local.inventory"
HANDLER = """
const plain = handlers["intake-register.register"];
handlers["intake-register.register"] = (args) => {
  const { input, state } = args;
  const ask = { state: { asked: true }, effect: { kind: "interaction", role: "reviewer",
    actions: ["confirm"], schema: { type: "object" }, data: {} } };
  if (input.title === "ask" || state?.ordered) return ask;
  if (input.title === "order") return { state: { ordered: true }, effect: { kind: "transaction",
    operation: "sell", key: input.order, units: 1, expires_at: input.deadline,
    payload: { order: input.order, amount: 1,
      changes: [{ resource: input.order, expected: 1, delta: -1 }] } } };
  return plain(args);
};
"""
DONE = ("completed", "failed", "cancelled")


def declare(service):
    """A service that may ask a reviewer and place an order that can be taken back."""
    service["input_schema"]["properties"].update(
        order={"type": "string"}, deadline={"type": "integer"}
    )
    service["interactions"] = [{"role": "reviewer", "actions": ["confirm"]}]
    service["transactions"] = {
        "sell": {
            "target": TARGET,
            "currency": CURRENCY,
            "key_namespace": "register.stock",
            "mode": "atomic",
            "batch": "atomic",
            "max_attempts": 3,
            "business_key": {"input_pointer": "/order", "payload_pointer": "/order"},
            "compensation": {
                "copy_fields": ["order"],
                "units_field": "amount",
                "payload_schema": {"type": "object"},
            },
            "payload_schema": {"type": "object"},
        }
    }


def package(directory, manifest):
    customize(directory, manifest)
    declare(manifest["services"][0])
    with (directory / "runtime/worker.mjs").open("a") as worker:
        worker.write(HANDLER)


def states(client, rid):
    """The states of the request in order, without repetitions."""
    seen = []
    with client.stream("events", request_id=rid, cursor=0) as response:
        for line in response:
            if line.startswith(b"data:"):
                status = json.loads(line[5:])["status"]
                if seen[-1:] != [status]:
                    seen.append(status)
                if status in DONE:
                    break
    return seen


class Development:
    """An order of the inventory is approved and taken back by the operator of the Host."""

    def __init__(self, admin, target):
        self.admin, self.target = admin, target

    def act(self, rid, action, **extra):
        about = {**self.target, "request_id": rid, "action": action}
        if action != "review":
            about["digest"] = self.act(rid, "review")["plan"]["digest"]
        return self.admin.call("service.transaction.local", **about, **extra)

    def apply(self, rid, order):
        self.act(rid, "define", resource=order, capacity=10)
        self.act(rid, "approve")

    def undo(self, rid):
        self.act(rid, "rollback")


class Cluster:
    """The same order, dispatched to a target that the test stands for."""

    def __init__(self, pool):
        self.pool, self.orders = pool, {}

    def settle(self, actor, role, key):
        actor.send(role, key)
        proof = {
            "digest": actor.approved[key],
            "receipt": uuid.uuid4().hex,
            "units": 1,
            "attempt": 1,
            "verdict": "applied",
            "closed": True,
        }
        actor.command("observer", "observe", key=key, evidence=proof)

    def apply(self, rid, order):
        actor = Actor(self.pool.url, self.pool.cfg)
        actor.id = rid
        [item] = self.pool.rpc("get", request_id=rid)["pending_transactions"]
        key = item["key"]
        actor.approved[key] = item["digest"]
        limit = actor.now + 300_000
        actor.command(
            "approver", "approve", key=key, digest=item["digest"], until=limit
        )
        actor.claim()
        self.settle(actor, "worker", key)
        self.orders[rid] = (actor, key, order)

    def undo(self, rid):
        actor, key, order = self.orders[rid]
        actor.claim("compensator")
        undo = uuid.uuid4().hex
        spec = {
            "key": undo,
            "target": TARGET,
            "currency": CURRENCY,
            "units": 1,
            "payload": {"order": order, "amount": 1},
            "expires_at": actor.now + 600_000,
            "reverse": key,
        }
        early = {"op": "finish", "status": "cancelled"}
        actor.post("compensator", early, "needs_reconciliation")
        actor.approve("compensator", spec)
        self.settle(actor, "compensator", undo)
        actor.post("compensator", early)


def begin(client, title, status, **extra):
    rid = client.rpc(
        "submit",
        request_key=uuid.uuid4().hex,
        input={"title": title, **extra},
        interaction_mode="interactive",
    )["request_id"]
    wait(client, rid, [status])
    return rid


def take_back(client, rid):
    client.rpc("cancel", request_id=rid, command_id=uuid.uuid4().hex)


def ordered(client, business):
    """A request whose order was carried out and that waits for a person."""
    order = uuid.uuid4().hex
    limit = int(time.time() * 1000) + 600_000
    rid = begin(client, "order", "blocked", order=order, deadline=limit)
    business.apply(rid, order)
    wait(client, rid, ["waiting_interaction"])
    return rid


def cancelled(client, business):
    """Cancels a request that waits for a person, one that computes, and one whose order is out."""
    found = {}
    for name, title, status in (
        ("person", "ask", "waiting_interaction"),
        ("computing", "slow 8000", "running"),
    ):
        rid = begin(client, title, status)
        take_back(client, rid)
        wait(client, rid, ["cancelled"])
        found[name] = states(client, rid)
    rid = ordered(client, business)
    take_back(client, rid)
    time.sleep(2)
    held = client.rpc("get", request_id=rid)
    assert held["status"] == "cancelling", held
    business.undo(rid)
    wait(client, rid, ["cancelled"])
    found["dispatched"] = states(client, rid)
    return found


def development(pool, work):
    host, origin = start(pool.host, pool.root / "dev", None, pool.out)
    try:
        admin = Client(origin, timeout=90)
        service = pool.cfg["service"]
        package = Path(pool.cfg["packages"][pool.cfg["digest"]])
        target = activate(admin, package, service)
        client = grants(admin, {service: target})["alice"][service]
        return work(client, Development(admin, target))
    finally:
        stop(host)


def keep(pool, name, found):
    (pool.out / f"{name}.json").write_text(json.dumps(found, indent=2))
    print(json.dumps(found, indent=1), flush=True)


def deploy(pool):
    _sign(pool)
    pool.cfg["transaction_targets"] = {
        "sell": {
            "target": TARGET,
            "currency": CURRENCY,
            "key_namespace": "register.stock",
            "idempotent": True,
            "lookup": True,
            "close_attempt": True,
            "atomic": True,
            "compensate": True,
            "result_lookup": False,
            "max_units": 10,
        }
    }
    pool.start("control")


def cancel(args):
    """AK-06: a cancelled request goes through the same states on both hosts."""
    with scene(args, change=package, lease_ms=15000) as pool:
        deploy(pool)
        pool.start("runtime")
        caller = External(pool.url, pool.scope, pool.tokens["requester"])
        found = {"cluster": cancelled(caller, Cluster(pool))}
        found["development"] = development(pool, cancelled)
        keep(pool, "cancel", found)
        expected = {
            "person": ["queued", "running", "waiting_interaction", *STOPPED],
            "computing": ["queued", "running", *STOPPED],
            "dispatched": [
                *("queued", "running", "blocked", "queued", "running"),
                *("waiting_interaction", *STOPPED),
            ],
        }
        assert found == {"cluster": expected, "development": expected}, found


STOPPED = ("cancelling", "cancelled")


def summary(pool, rid):
    """What an operator reads about the request: its timeline, its error, and what is stored."""
    row = pool.row(rid)
    kept = {
        k: row.get(k)
        for k in ("status", "pending", "cancelled_by", "interaction", "wake_at", "lease_losses")
    }
    error = row.get("error") or {}
    return {
        "timeline": [[e["type"], e["status"]] for e in pool.timeline(rid)],
        "error": {k: error[k] for k in sorted(error) if k != "message"},
        "told": bool(error.get("message")),
        "kept": kept,
    }


def withdrawals(pool):
    """Returns what sets the packages that may no longer run."""
    policy = pool.root / "withdrawals.json"
    policy.touch(mode=0o600)

    def withdraw(*digests):
        policy.write_text(json.dumps({"version": 1, "digests": digests}))

    withdraw()
    pool.cfg["withdrawals_file"] = str(policy)
    return withdraw


def deny(pool, withdraw):
    """A request whose package was withdrawn while it computed."""
    rid = pool.submit("slow 3000")
    until(lambda: pool.row(rid)["status"] == "running")
    withdraw(pool.cfg["digest"])
    return rid, pool.settled(rid)


def stops(args):
    """A refused step, a lost right to run, lost nodes and a resolved cancel in a cluster."""
    with scene(args, change=package, lease_ms=4000, retry_limit=1) as pool:
        withdraw = withdrawals(pool)
        deploy(pool)
        node = pool.start("runtime")
        found = {}
        refused = pool.submit("fail")
        pool.settled(refused)
        found["refused"] = summary(pool, refused)
        denied, row = deny(pool, withdraw)
        found["denied"] = summary(pool, denied)
        pool.rpc(
            "resolve",
            "admin",
            request_id=denied,
            revision=row["revision"],
            action="cancel",
            reason="不再需要",
            command_id="end",
        )
        found["resolved"] = summary(pool, denied)
        withdraw()
        lost = pool.submit("until " + str(int(time.time() * 1000) + 3600_000))
        epoch = 0
        for _ in range(2):

            def working(since=epoch):
                row = pool.row(lost)
                return row["status"] == "running" and row["epoch"] > since and row["epoch"]

            epoch = until(working)
            crash(node)
            node = pool.start("runtime")
        pool.settled(lost)
        found["lost"] = summary(pool, lost)
        keep(pool, "stops", found)
        for name, (events, code, pending, more) in STOPS.items():
            seen, kept = found[name], found[name]["kept"]
            assert seen["timeline"] == [["request.accepted", "queued"], *events], seen
            assert seen["error"]["code"] == code and seen["told"], seen
            assert kept["status"] == events[-1][1] and kept["pending"] == pending, seen
            assert kept["interaction"] is None and kept["wake_at"] is None, seen
            assert {k: kept[k] for k in more} == more, seen


STARTED = ["request.started", "running"]
BLOCKED = ["request.blocked", "blocked"]
# The events after the acceptance, the error, what the request waits for, and other stored facts.
STOPS = {
    "refused": ([STARTED, ["request.failed", "failed"]], "domain_service_rejected", None, {}),
    "denied": ([STARTED, BLOCKED], "execution_denied", "execution_denied", {}),
    "resolved": (
        [STARTED, BLOCKED, *([f"request.{status}", status] for status in STOPPED)],
        "execution_denied",
        None,
        {"cancelled_by": "admin"},
    ),
    "lost": (
        [STARTED, STARTED, BLOCKED],
        "lease_losses_exhausted",
        "lease_losses_exhausted",
        {"lease_losses": 2},
    ),
}


def upgraded(args):
    """Requests that an older Host left blocked, stopping, waiting and computing go on."""
    with scene(args, change=package, lease_ms=4000) as pool:
        withdraw = withdrawals(pool)
        current, pool.host = pool.host, Path(os.environ["DEVDESK_BASE_HOST"]).resolve()
        assert current.read_bytes() != pool.host.read_bytes(), "use two distinct builds"
        deploy(pool)
        pool.start("runtime")
        client = External(pool.url, pool.scope, pool.tokens["requester"])
        business = Cluster(pool)
        denied, _ = deny(pool, withdraw)
        withdraw()
        stopping = ordered(client, business)
        take_back(client, stopping)
        person = begin(client, "ask", "waiting_interaction")
        computing = begin(client, "slow 8000", "running")
        for proc in pool.processes:
            crash(proc)
        left = {name: pool.row(rid) for name, rid in (("denied", denied), ("stopping", stopping))}
        assert left["denied"]["status"] == "blocked", left
        assert left["stopping"]["status"] == "cancelling", left

        pool.host = current
        pool.start("control")
        pool.start("runtime")
        client = External(pool.url, pool.scope, pool.tokens["requester"])
        business.orders[stopping][0].url = pool.url
        pool.rpc(
            "resolve",
            "admin",
            request_id=denied,
            revision=left["denied"]["revision"],
            action="resume",
            reason="许可已恢复",
            command_id="go-on",
        )
        business.undo(stopping)
        take_back(client, person)
        found = {}
        for name, rid, end in (
            ("denied", denied, "completed"),
            ("stopping", stopping, "cancelled"),
            ("person", person, "cancelled"),
            ("computing", computing, "completed"),
        ):
            wait(client, rid, [end])
            found[name] = states(client, rid)
        keep(pool, "upgraded", found)
        assert found["person"][-2:] == list(STOPPED), found


CASES = {"cancel": cancel, "stops": stops, "upgraded": upgraded}

if __name__ == "__main__":
    main(__doc__, CASES)
