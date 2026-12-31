"""AC-16 for business transactions: many orders at once while everything around them fails.

Clerks submit, approve, withdraw approvals, refuse, cancel and ask for refunds after the sale. At the
same time Controls, Runtimes, Adapters and targets die, their ways to the database are cut, silent
or slow, and the targets lose answers, refuse, give back less or do not know. In the end the faults
stop, everything still open is settled by the actions the platform offers, and I1 to I11 are read from
the ledgers of the targets and from the database. `--seed` repeats the choices, not their timing.
"""

import argparse
import contextlib
import json
import random
import threading
import time
from collections import Counter
from pathlib import Path

import runtime_invariants
import runtime_saga_contract as contract
from domain_runtime import ROOT, until
from runtime_clients import SESSIONS, Line, at, spared
from runtime_invariants_planted import get
from runtime_pool import crash, post
from runtime_saga import adapter, db, deployment, pool_sql
from runtime_saga_orders import PAID, SHIP, declared, package
from runtime_transactions_http import uid

CLERKS = 5
TARGETS = ("bank", "stock", "sales")
PLANS = {
    "sale": contract.SALE,
    "paid": [PAID],
    "shipped": [PAID, SHIP],
}
# What a target does wrong, always with the next call only, or until the fault is over.
FAULTS = [
    ("charge", {"lose": True, "once": True}),
    ("charge", {"reject": True, "once": True}),
    ("charge", {"negative": True, "once": True}),
    ("refund", {"lose": True, "once": True}),
    ("refund", {"reject": True, "once": True}),
    ("refund", {"partial": 1500, "once": True}),
    ("reserve", {"lose": True, "once": True}),
    ("record", {"lose": True, "once": True}),
    ("confirm", {"withhold_body": True, "once": True}),
    ("ship", {"lose": True, "once": True}),
    ("charge", {"processing": True, "no_close": True}),
    ("refund", {"processing": True, "no_close": True}),
    ("charge", {"delay": 1500}),
]
# The first question also ends the right to send. After the 600 ms of the other suites an order on a
# slow machine loses one permit after the other, and waits longer for each new one.
PROBE = {"after_ms": 5500, "pauses_ms": [500, 1000, 2000], "idle_ms": 1500}
OVER = ("completed", "failed", "cancelled")


class Fleet:
    """The processes of the deployment, each with its own way to the database."""

    def __init__(self, pool, seconds, seed):
        self.pool, self.seed = pool, seed
        self.end = time.monotonic() + seconds
        self.members = {"control": [], "runtime": [], "adapter": []}
        self.kills, self.network, self.wrong = Counter(), Counter(), Counter()
        self.lock = threading.Lock()
        self.lines, self.sessions = [], 0
        self.direct = pool.cfg["database"]

    def going(self):
        return time.monotonic() < self.end

    def start(self, role):
        line = Line(at(self.direct))
        self.pool.callback(line.close)
        self.lines.append(line)
        with self.lock:
            self.pool.cfg["database"] = line.through(self.direct)
            try:
                process = adapter(self.pool) if role == "adapter" else self.pool.start(role)
            finally:
                self.pool.cfg["database"] = self.direct
            process.url, process.line = self.pool.url, line
        self.members[role].append(process)
        return process

    def killer(self):
        dice = random.Random(f"killer/{self.seed}")
        while self.going():
            time.sleep(2 + 3 * dice.random())
            role = dice.choice(["control", "runtime", "adapter", "adapter", *TARGETS])
            if role in TARGETS:
                self.kills[role] += 1
                self.pool.targets[role].crash()
                time.sleep(2 * dice.random())
                self.pool.targets[role].start()
                continue
            victim = dice.choice(self.members[role])
            if spared(self.pool, victim, self.members["runtime"]):
                self.kills["spared"] += 1
                continue
            self.kills[role] += 1
            crash(victim)
            self.members[role].remove(victim)
            self.start(role)

    def weather(self):
        dice = random.Random(f"weather/{self.seed}")
        while self.going():
            time.sleep(1 + 3 * dice.random())
            for one in self.lines:
                one.forget()
            self.sessions = max(self.sessions, int(pool_sql(self.pool, SESSIONS)))
            line = dice.choice([p for group in self.members.values() for p in group]).line
            kind = dice.choice(["cut", "silent", "slow"])
            self.network[kind] += 1
            if kind == "cut":
                line.cut()
                continue
            if kind == "silent":
                line.freeze()
            else:
                line.delay = 0.02 + 0.05 * dice.random()
            time.sleep(1 + 4 * dice.random())
            line.thaw()
            line.delay = 0

    def saboteur(self):
        """The targets misbehave. Their files are gone once the faults are over."""
        dice = random.Random(f"targets/{self.seed}")
        while self.going():
            time.sleep(0.5 + 1.5 * dice.random())
            action, what = dice.choice(FAULTS)
            place = {"charge": "bank", "refund": "bank", "record": "sales", "ship": "sales"}.get(action, "stock")
            path = self.pool.root / place / (action + ".fault")
            path.write_text(json.dumps(what))
            self.wrong[f"{action}/{next(iter(what))}"] += 1
            if not what.get("once"):
                time.sleep(1 + 3 * dice.random())
                path.unlink(missing_ok=True)
        for path in self.pool.root.glob("*/*.fault"):
            path.unlink(missing_ok=True)

    def ask(self, role, path, payload):
        """One call to some Control. None: no answer, or a refusal to try again."""
        url = random.choice(self.members["control"]).url
        with contextlib.suppress(AssertionError, OSError, IndexError, ValueError):
            reply = post(url, self.pool.tokens[role], path, payload)
            return reply.get("result", reply)
        return None

    def rpc(self, role, method, **params):
        params = dict(self.pool.scope, **params)
        return self.ask(role, "/rpc", {"method": "service." + method, "params": params})

    def business(self, role, rid, kind, command=None, **more):
        body = {"command_id": command or uid(), "command": dict(kind=kind, **more)}
        return self.ask(role, "/transactions/" + rid, body)


class Clerk:
    """Runs one order after the other to its end, as a person with the page would do it."""

    def __init__(self, fleet, number):
        self.fleet, self.dice = fleet, random.Random(f"clerk{number}/{fleet.seed}")
        self.confirmed, self.did = [], Counter()
        self.stuck = []

    def run(self):
        while self.fleet.going():
            name = self.dice.choice(["sale", "paid", "paid", "shipped"])
            order = uid()
            body = {
                "order": order,
                "deadline": int(time.time() * 1000) + 1200000,
                "amount": 10000,
                "atomic": False,
                "plan": PLANS[name],
            }
            ended = self.follow(name, body)
            if ended and ended["status"] == "completed" and self.dice.random() < 0.5:
                self.later(order, body)

    def later(self, order, body):
        """Two refunds after the sale that together would be more than it took."""
        [(receipt, units)] = db(
            self.fleet.pool, "bank", "select receipt,units from postings where subject=? and action='charge'", order
        )
        for part in (units - 3000, 5000):
            number = uid()
            refund = {"id": number, "receipt": receipt, "amount": part}
            plan = [contract.step("refund", part, key=number, refund=number)]
            self.follow("refund", body | {"plan": plan, "refund": refund})

    def follow(self, name, body):
        self.did[name] += 1
        key = uid()
        receipt = None
        while receipt is None:
            receipt = self.fleet.rpc("requester", "submit", request_key=key, input=body)
            if receipt is None:
                if not self.fleet.going():
                    break
                time.sleep(0.3)
        # Whoever got no answer asks again until there is one. Nothing may stay in the dark.
        while receipt is None:
            receipt = self.fleet.rpc("requester", "submit", request_key=key, input=body)
            time.sleep(0.3)
        rid = receipt["request_id"]
        self.confirmed.append({"key": key, "id": rid, "input": body})
        cancel_after = self.dice.randrange(4) if name != "refund" and self.dice.random() < 0.3 else None
        return self.attend(rid, cancel_after)

    def attend(self, rid, cancel_after):
        approved, stop, patience = 0, uid(), time.monotonic() + 400
        while time.monotonic() < patience:
            view = self.fleet.rpc("requester", "get", request_id=rid)
            if view is None:
                time.sleep(0.3)
                continue
            if view["status"] in OVER:
                self.confirmed[-1] |= {"status": view["status"], "result": view["result"]}
                self.did["ended " + view["status"]] += 1
                return view
            if cancel_after == approved:
                if self.fleet.rpc("requester", "cancel", request_id=rid, command_id=stop):
                    self.did["cancel"] += 1
                    cancel_after = None
            step = view["saga_next"] or {}
            if step.get("op") == "approve":
                approved += self.decide(rid, step)
            elif step.get("op") == "review":
                self.repair(rid, view, step)
            time.sleep(0.15)
        self.stuck.append({"id": rid, "status": view and view["status"], "next": view and view["saga_next"], "error": view and view["error"], "handling": view and view.get("handling")})
        return None

    def decide(self, rid, step):
        about = {"key": step["key"], "digest": step["digest"]}
        until_ms = step["expires_at"]
        chance = self.dice.random()
        if chance < 0.04 and self.fleet.going():
            asked = self.fleet.business(
                "approver", rid, "reject", attempt=step["attempt"], reason="wrong amount", **about
            )
            self.did["reject"] += bool(asked)
            return 0
        if not self.fleet.business("approver", rid, "approve", until=until_ms, **about):
            return 0
        self.did["approve"] += 1
        if chance > 0.94 and self.fleet.going():
            self.did["revoke"] += bool(self.fleet.business("approver", rid, "revoke", until=until_ms, **about))
        return 1

    def repair(self, rid, view, step):
        """An administrator takes the first action the order itself offers."""
        offered = {a["action"] for a in (view.get("handling") or {}).get("actions", [])}
        common = {"request_id": rid, "revision": view["revision"], "command_id": uid(), "reason": "checked with the target"}
        key = step.get("key")
        if "replace_undo" in offered and key:
            done = self.fleet.rpc("admin", "resolve", action="replace_undo", key=self.origin(rid, key), **common)
            self.did["replace_undo"] += bool(done)
        elif "extend_probes" in offered and key:
            audit = self.fleet.business("admin", rid, "audit", key=key)
            if audit:
                state = audit["audit"]
                self.fleet.business(
                    "admin", rid, "extend_probes", key=key, revision=state["revision"], limit=state["probes"] + 5,
                    until=int(time.time() * 1000) + 600000, reason="the target is back",
                )
        elif "accept_residual" in offered and not self.fleet.going() and step.get("residual"):
            items = [{"key": self.origin(rid, key), "units": step["residual"]}]
            done = self.fleet.rpc("admin", "resolve", action="accept_residual", items=items, responsible="lin", **common)
            self.did["accept_residual"] += bool(done)
        time.sleep(0.5)

    def origin(self, rid, key):
        """The forward operation that a refused inverse belongs to."""
        audit = self.fleet.business("observer", rid, "audit", key=key)
        return ((audit or {}).get("audit") or {}).get("reverse") or key


def chaos(args, layout):
    with deployment(
        args, change=package, declared=declared(), capabilities={"probe": PROBE}
    ) as pool:
        pool.cfg["retry_limit"] = 100
        pool.cfg["parallel_requests"] = 4
        pool.reset()
        if layout == 2:
            first = pool.rpc(
                "submit",
                request_key=uid(),
                input={"order": uid(), "deadline": int(time.time() * 1000) + 600000, "amount": 1, "plan": []},
            )["request_id"]
            pool.wait(first, "completed")
            contract.split(pool, first)
        for process in pool.peers + pool.adapters:
            crash(process)
        pool.peers, pool.adapters = [], []
        fleet = Fleet(pool, args.seconds, args.seed)
        for role in ("control", "control", "runtime", "runtime", "adapter", "adapter"):
            fleet.start(role)
        print(f"layout {layout}, seed {args.seed}", flush=True)
        clerks = [Clerk(fleet, n) for n in range(CLERKS)]
        work = [threading.Thread(target=c.run) for c in clerks]
        work += [threading.Thread(target=t) for t in (fleet.killer, fleet.weather, fleet.saboteur)]
        for thread in work:
            thread.start()
        for thread in work:
            thread.join()
        did = sum((c.did for c in clerks), Counter())
        report = {
            "seed": args.seed,
            "seconds": args.seconds,
            "did": did,
            "kills": fleet.kills,
            "network": fleet.network,
            "most_sessions": fleet.sessions,
            "targets": fleet.wrong,
            "stuck": [s for c in clerks for s in c.stuck],
        }
        report |= scan(pool, fleet, clerks)
        (args.out / f"saga-races-{layout}.json").write_text(json.dumps(report, indent=1))
        print(json.dumps(report)[:3000], flush=True)
        assert not report["stuck"], report["stuck"][:2]
        assert not report["violations"], report["violations"]
        assert did["ended completed"] and did["ended cancelled"] and did["ended failed"], did
        assert did["approve"], did
        assert all(fleet.kills[role] for role in ("control", "runtime", "adapter")), fleet.kills
        size = report["looked_at"]
        assert size["postings"] and size["calls"] and size["feed"] == size["events"], size


def scan(pool, fleet, clerks):
    """The last word have the ledgers of the targets, the database and the objects."""
    waiting = "SELECT count(*) FROM runtime_record WHERE kind='archive' AND due IS NOT NULL"
    sql = runtime_invariants.psql(pool.database)
    until(lambda: sql(waiting) == "0", 240)
    pool.url = fleet.members["control"][0].url
    scope = sql("SELECT scope FROM runtime_authority WHERE enabled ORDER BY cursor DESC LIMIT 1")
    facts = runtime_invariants.load(
        sql,
        targets={name: pool.root / name / "target.db" for name in TARGETS},
        store={k: pool.cfg[k] for k in ("bucket", "access", "secret")},
        clients=[c for clerk in clerks for c in clerk.confirmed],
        feeds={scope: runtime_invariants.follow(pool, get)},
    )
    size = runtime_invariants.counted(facts)
    size["events"] = sum(e["scope"] == scope for e in facts["events"])
    return {"looked_at": size, "violations": runtime_invariants.violations(facts)}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--seconds", type=int, default=120)
    parser.add_argument("--seed", default=uid()[:8])
    parser.add_argument("--layout", type=int, choices=[1, 2])
    arguments = parser.parse_args()
    for number in [arguments.layout] if arguments.layout else [1, 2]:
        chaos(arguments, number)
