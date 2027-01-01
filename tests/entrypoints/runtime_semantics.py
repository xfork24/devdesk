"""One signed package behaves the same in the development Host and in a cluster."""

import json
import secrets
import shutil
import sqlite3
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from domain_runtime import ROOT
from domain_services import Client, External, activate, grants, start, stop, uid, wait
from runtime_release import _sign
from runtime_scenes import PROCESSOR, customize, main, scene

CARD = "intake-register.card:1"
HANDLER = """
const other = handlers["intake-register.register"];
handlers["intake-register.register"] = (args) => {
  const { input, state, receipt } = args;
  const [verb, key, value] = input.title.split(" ");
  const done = (result) => ({ state: { phase: "done" }, effect: { kind: "complete", files: [], result } });
  const act = (phase, effect) => ({ state: { phase }, effect });
  switch (verb) {
    case "who":
      return done({ requester: args.requester_id, created: args.created_at, claimed: input.requester_id });
    case "keep":
      if (!state) return act("save", { kind: "business", operation: "save", key, expected_revision: 0,
        data: value === "bad" ? { amount: "many" } : value === "more" ? { amount: 1, extra: 1 } : { amount: 7 } });
      return done({ receipt });
    case "load":
      if (!state) return act("load", { kind: "business", operation: "load", key });
      return done({ receipt });
    case "ask":
      if (!state) return act("ask", { kind: "interaction", role: "reviewer", actions: ["confirm"],
        schema: { type: "object" }, data: {} });
      if (state.phase === "ask") return act("save", { kind: "business", operation: "save", key,
        expected_revision: 0, data: { amount: 1 } });
      return done({ receipt });
    // Takes the next number of `key` with the completion itself. `stale` and `strict` start from
    // a revision that is wrong, and `strict` does not ask to be told.
    case "number": {
      if (!state || receipt.conflict)
        return { state: { told: receipt ?? null }, effect: { kind: "business", operation: "load", key } };
      const at = value && !state.told ? 9 : receipt.revision;
      const write = (name, revision) =>
        ({ operation: "save", key: name, data: { amount: at + 1 }, expected_revision: revision });
      return { state, effect: { kind: "complete", files: [], result: { number: at + 1, told: state.told },
        state: [write(`${key}-${at + 1}`, 0), write(key, at)],
        ...(value === "strict" ? {} : { on_conflict: "receipt" }) } };
    }
    case "foreign":
      return { state: null, effect: { kind: "complete", files: [], result: {},
        state: [{ operation: "load", key, data: { amount: 1 }, expected_revision: 0 }] } };
    case "read":
      if (!state) return act("read", { kind: "material", operation: "recognize",
        materials: args.files.map((f) => f.file_id),
        regions: Array.from({ length: Number(key) }, (_, i) => ({ key: `r${i}`, rect: [0, 0, 1, 1] })) });
      return done({ parts: receipt.materials[0].regions.length });
  }
  return other(args);
};
"""


# Longer than a cold handler takes to start on a busy machine.
STALL_MS = 10_000


def stateful(package, manifest):
    customize(package, manifest)
    path = package / manifest["entity_types"]
    types = json.loads(path.read_text())
    types[CARD] = {
        "name": "Card",
        "relations": {},
        "schema": {
            "type": "object",
            "required": ["amount"],
            "additionalProperties": False,
            "properties": {"amount": {"type": "integer"}},
        },
    }
    path.write_text(json.dumps(types))
    service = manifest["services"][0]
    service["input_schema"]["properties"].update(
        requester_id={"type": "string"}, created_at={"type": "integer"}
    )
    service["interactions"] = [{"role": "reviewer", "actions": ["confirm"]}]
    fixed = {"type_ref": CARD}
    service["operations"] = {
        "load": {
            "kind": "query",
            "target": "query.domain.entity",
            "effect": "state_get",
            "fixed": fixed,
        },
        "save": {
            "kind": "command",
            "target": "domain.entity.put",
            "effect": "state_put",
            "fixed": fixed,
        },
    }
    rpc = {"query.domain.entity", "domain.entity.put", *manifest["requires"]["rpc"]}
    manifest["requires"]["rpc"] = sorted(rpc)
    with (package / "runtime/worker.mjs").open("a") as worker:
        worker.write(HANDLER)


def run(client, title, states=("completed",), **params):
    rid = client.rpc(
        "submit", request_key=uid(), input={"title": title, **params.pop("extra", {})},
        **params,
    )["request_id"]
    return rid, wait(client, rid, list(states))


def behaviour(alice, bob, reviewer, hurry):
    seen = {}
    forged = {"requester_id": "forged", "created_at": 99}
    before = int(time.time() * 1000) - 5000
    first, again = (run(alice, "who", extra=forged)[1]["result"] for _ in range(2))
    someone = run(bob, "who")[1]["result"]
    assert first["claimed"] == "forged" and len(first["requester"]) == 64, first
    assert before < first["created"] <= int(time.time() * 1000) + 5000, first
    assert first["requester"] == again["requester"] != someone["requester"]
    seen["identity"] = "stable, separate, not forged"

    for name in ("bad", "more"):
        rid, denied = run(alice, f"keep {name} {name}", ["failed"])
        seen[name] = {k: denied["error"][k] for k in ("code", "message")}
        seen[name]["left"] = run(alice, f"load {name}")[1]["result"]["receipt"]
    _, denied = run(alice, f"keep {'x' * 129}", ["failed"])
    seen["long key"] = denied["error"]["code"]
    seen["kept"] = run(alice, "keep good")[1]["result"]["receipt"]
    seen["loaded"] = run(alice, "load good")[1]["result"]["receipt"]

    seen["together"] = together(alice)

    # A person takes longer than a step, or the whole request, may.
    rid, asked = run(
        alice, "ask card", ["waiting_interaction"], interaction_mode="interactive"
    )
    hurry(rid)
    time.sleep(STALL_MS / 1000 + 1)
    q = asked["interaction"]
    reviewer.rpc(
        "respond",
        command_id=uid(),
        request_id=rid,
        interaction_id=q["interaction_id"],
        revision=q["revision"],
        action="confirm",
        answer={},
    )
    seen["answered late"] = wait(alice, rid, ["completed"])["result"]
    return seen


def together(alice):
    """A number, its entry and the delivery: all of them or none."""

    def kept(key):
        return run(alice, f"load {key}")[1]["result"]["receipt"]

    seen = {}
    for title in ("number day", "number day stale"):
        row = run(alice, title)[1]
        seen[title] = {k: row[k] for k in ("result", "status")}
    assert seen["number day"]["result"] == {"number": 1, "told": None}, seen
    told = {"conflict": True, "conflicts": [{"operation": "save", "key": "day"}]}
    assert seen["number day stale"]["result"] == {"number": 2, "told": told}, seen
    for title in ("number day strict", "foreign day"):
        row = run(alice, title, ["failed"])[1]
        assert row["result"] is None, row
        seen[title] = row["error"]["code"]
    assert seen["number day strict"] == "revision_conflict", seen
    # Neither refusal wrote anything, not even the entry that was free.
    seen["day"], seen["entries"] = kept("day"), [kept(f"day-{n}") for n in (1, 2, 10)]
    assert seen["day"] == {"key": "day", "revision": 2, "data": {"amount": 2}}, seen
    assert [entry["revision"] for entry in seen["entries"]] == [1, 1, 0], seen
    return seen


def rivals(alice, orders=16):
    """Orders that want the next number at once, every second one cancelled on the way: the
    delivered ones have the numbers from 1 without a gap, and a cancelled one has none."""

    def order(n):
        rid = alice.rpc("submit", request_key=uid(), input={"title": "number rush"})["request_id"]
        if n % 2:
            time.sleep(n * 0.02)
            alice.rpc("cancel", request_id=rid, command_id=uid())
        return wait(alice, rid, ["completed", "cancelled"])

    with ThreadPoolExecutor(orders) as crowd:
        rows = list(crowd.map(order, range(orders)))
    numbers = sorted(r["result"]["number"] for r in rows if r["status"] == "completed")
    assert len(numbers) >= orders // 2, rows
    assert numbers == list(range(1, len(numbers) + 1)), numbers
    assert all(not r["result"] for r in rows if r["status"] == "cancelled"), rows
    last = run(alice, "load rush")[1]["result"]["receipt"]
    assert (last["revision"], last["data"]) == (len(numbers), {"amount": len(numbers)}), last
    return {"delivered": len(numbers), "cancelled": orders - len(numbers)}


def development(pool, package):
    host, origin = start(pool.host, pool.root / "dev", None, pool.out)
    try:
        admin = Client(origin, timeout=90)
        service = pool.cfg["service"]
        people = grants(admin, {service: activate(admin, package, service)})
        (ledger,) = (pool.root / "dev").rglob("domain-services.sqlite3")

        def hurry(rid):
            """The request may work for one more second."""
            with sqlite3.connect(ledger, timeout=20) as db:
                db.execute(
                    "UPDATE requests SET body=json_set(body,'$.deadline',?) WHERE id=?",
                    (int(time.time() * 1000) + 1000, rid),
                )

        alice, bob, editor = (people[n][service] for n in ("alice", "bob", "editor"))
        print("development:", rivals(alice), flush=True)
        return behaviour(alice, bob, editor, hurry)
    finally:
        stop(host)


def parity(args):
    """AK-08, AK-09, AK-11: who asked, what may be kept, and how long a person may take."""
    with scene(args, change=stateful, stall_ms=STALL_MS) as pool:
        _sign(pool)
        package = Path(pool.cfg["packages"][pool.cfg["digest"]])
        token = secrets.token_hex(24)
        pool.cfg["tokens"][token] = {"role": "requester", "principal": "bob"}
        pool.start("control")
        pool.start("runtime")
        tokens = [pool.tokens["requester"], token, pool.tokens["reviewer"]]
        people = [External(pool.url, pool.scope, t) for t in tokens]
        print("cluster:", rivals(people[0]), flush=True)
        cluster = behaviour(*people, lambda _: None)
        local = development(pool, package)
        assert cluster == local, (cluster, local)
        (pool.out / "semantics.json").write_text(json.dumps(cluster, indent=2))


def batches(args):
    """AK-05: a long recognition counts each batch as progress."""
    with scene(args, change=stateful, stall_ms=2500) as pool:
        (pool.sdk / "delay").write_text("2")
        pool.start("control")
        pool.start("runtime")
        rid = pool.submit("read 40", files=[pool.upload()])
        row = pool.settled(rid)
        assert row["status"] == "completed" and row["result"] == {"parts": 4}, row
        assert pool.calls() == 4 and pool.row(rid)["epoch"] == 1


CASES = {"parity": parity, "batches": batches}

if __name__ == "__main__":
    main(__doc__, CASES)
