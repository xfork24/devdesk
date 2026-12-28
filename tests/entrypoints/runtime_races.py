"""Several Controls and Runtimes work on the same keys and die at random. Afterwards plain SQL,
which shares no code with the services, looks for anything that must never happen."""

import argparse
import contextlib
import json
import random
import subprocess
import threading
import time
import uuid
from collections import Counter
from pathlib import Path

from domain_runtime import ROOT, until
from runtime_pool import crash, post
from runtime_scenes import scene
from runtime_semantics import stateful

CARDS = 3
RUNNING = 10
ADDER = """
const before = handlers["intake-register.register"];
handlers["intake-register.register"] = (args) => {
  const [verb, key] = args.input.title.split(" ");
  if (verb !== "add") return before(args);
  const { state, receipt } = args;
  const act = (phase, effect) => ({ state: { phase }, effect });
  const load = () => act("load", { kind: "business", operation: "load", key });
  if (!state) return load();
  if (state.phase === "load") return act("save", { kind: "business", operation: "save", key,
    expected_revision: receipt.revision, on_conflict: "receipt",
    data: { amount: (receipt.data?.amount ?? 0) + 1 } });
  if (receipt.conflict) return load();
  return { state: { phase: "done" }, effect: { kind: "complete", files: [],
    result: { title: args.input.title, confirmed: false } } };
};
"""


def package(directory, manifest):
    stateful(directory, manifest)
    with (directory / "runtime/worker.mjs").open("a") as worker:
        worker.write(ADDER)


class Load:
    """Callers that send everything twice, to two Controls, and never mind an error."""

    def __init__(self, pool, seconds):
        self.pool, self.end = pool, time.monotonic() + seconds
        self.controls, self.runtimes = [], []
        self.sent, self.answers = {}, {}
        self.faults, self.kills = [], Counter()
        self.lock = threading.Lock()

    def start(self, role):
        with self.lock:
            process = self.pool.start(role)
            process.url = self.pool.url
        (self.controls if role == "control" else self.runtimes).append(process)
        return process

    def going(self):
        return time.monotonic() < self.end

    def call(self, method, role, **params):
        control = random.choice(self.controls)
        body = {
            "method": "service." + method,
            "params": dict(self.pool.scope, **params),
        }
        return post(control.url, self.pool.tokens[role], "/rpc", body)["result"]

    def caller(self, seed):
        dice = random.Random(seed)
        while self.going():
            key = uuid.uuid4().hex
            add = dice.random() < 0.7
            title = f"add card{dice.randrange(CARDS)}" if add else "steps 4"
            self.sent[key] = title
            for _ in range(2):
                with contextlib.suppress(AssertionError, OSError):
                    answer = self.call(
                        "submit", "requester", request_key=key, input={"title": title}
                    )
                    rid = answer["request_id"]
                    if self.answers.setdefault(key, rid) != rid:
                        self.faults.append(f"{key} was accepted twice")
                    if not add and dice.random() < 0.2:
                        self.call(
                            "cancel", "requester", request_id=rid, command_id=key
                        )
            time.sleep(dice.random() * 0.2)

    def gatekeeper(self):
        """Pauses the service for a moment again and again. It needs the scope for itself."""
        waits = []
        while self.going():
            for paused in (True, False):
                with contextlib.suppress(AssertionError, OSError):
                    health = self.call("health", "admin")
                    revision = (health["admission"] or {}).get("revision", 0)
                    start = time.monotonic()
                    self.call(
                        "admission",
                        "admin",
                        paused=paused,
                        expected_revision=revision,
                        command_id=uuid.uuid4().hex,
                    )
                    waits.append(time.monotonic() - start)
                time.sleep(0.2)
            time.sleep(2)
        self.waits = waits

    def reader(self):
        """In every snapshot the events are 1..n without a gap."""
        while self.going():
            low, high, count, cursor = self.pool.sql(
                """SELECT coalesce(min(e.cursor),1),coalesce(max(e.cursor),0),count(e.cursor),
                   (SELECT cursor FROM runtime_authority) FROM runtime_events e"""
            ).split("|")
            if not (low == "1" and high == count == cursor):
                self.faults.append(f"events {low}..{high}, {count} of {cursor}")
            time.sleep(0.05)

    def killer(self, seed):
        dice = random.Random(seed)
        while self.going():
            time.sleep(1 + 2 * dice.random())
            role = dice.choice(["control", "runtime", "runtime"])
            group = self.controls if role == "control" else self.runtimes
            victim = dice.choice(group)
            crash(victim)
            self.kills[role] += 1
            self.start(role)
            group.remove(victim)


def rows(pool, query):
    text = pool.sql(f"SELECT coalesce(json_agg(q),'[]') FROM ({query}) q")
    return json.loads(text)


def nothing(pool, name, query):
    found = rows(pool, query)
    assert not found, (name, found[:3])


def invariants(pool, load):
    nothing(
        pool,
        "one request per key",
        """SELECT body#>>'{receipt,request_id}' id,count(*) FROM runtime_record
           WHERE kind='submission' GROUP BY 1 HAVING count(*)<>1""",
    )
    nothing(
        pool,
        "every request has its key",
        """SELECT key FROM runtime_record r WHERE kind='request' AND NOT EXISTS (
             SELECT 1 FROM runtime_record s WHERE s.kind='submission'
             AND s.body#>>'{receipt,request_id}'=r.key)""",
    )
    nothing(
        pool,
        "revisions follow each other",
        """SELECT request_id FROM runtime_events GROUP BY 1
           HAVING min(revision)<>1 OR max(revision)<>count(*)""",
    )
    nothing(
        pool,
        "the record is its last event",
        """SELECT r.key FROM runtime_record r WHERE r.kind='request'
           AND (r.body->>'revision')::int<>(SELECT max(revision) FROM runtime_events e
             WHERE e.request_id=r.key)""",
    )
    # A claim takes the next epoch, and only after the lease before it was over or given back.
    nothing(
        pool,
        "one holder at a time",
        """SELECT * FROM (SELECT request_id,event->>'type' kind,(event->>'epoch')::int epoch,
             (event->>'time_ms')::bigint at,
             lag((event->>'epoch')::int) OVER w epoch_before,
             lag(event->>'status') OVER w status_before,
             lag((checkpoint->>'until')::bigint) OVER w until_before
           FROM runtime_history WINDOW w AS (PARTITION BY request_id ORDER BY revision)) e
           WHERE kind='request.started' AND (epoch<>epoch_before+1
             OR status_before='running' AND at<until_before)
           OR kind<>'request.started' AND epoch<>epoch_before""",
    )
    nothing(
        pool,
        "each addition counts once",
        """WITH done AS (SELECT split_part(body#>>'{input,title}',' ',2) card,count(*) n
             FROM runtime_record WHERE kind='request' AND body->>'status'='completed'
             AND body#>>'{input,title}' LIKE 'add %' GROUP BY 1)
           SELECT * FROM done d WHERE NOT EXISTS (SELECT 1 FROM runtime_record e
             WHERE e.kind='entity' AND (e.body#>>'{data,amount}')::int=d.n
             AND (e.body->>'revision')::int=d.n)""",
    )
    nothing(
        pool,
        "additions end well",
        """SELECT key,body->>'status' status,body->'error' error FROM runtime_record
           WHERE kind='request' AND body#>>'{input,title}' LIKE 'add %'
           AND body->>'status'<>'completed'""",
    )
    assert int(pool.sql("SELECT deadlocks FROM pg_stat_database WHERE datname='postgres'")) == 0
    nothing(pool, "the counters are what the records say", "SELECT * FROM runtime_drift")
    # The limit on running requests, from the order in which the events were committed. A change
    # may commit after a later one, so the clock of the check never goes back.
    running, most, clock = {}, 0, 0
    for event in rows(
        pool,
        """SELECT request_id,(event->>'time_ms')::bigint at,event->>'status' status,
           (checkpoint->>'until')::bigint until FROM runtime_history ORDER BY cursor""",
    ):
        clock = max(clock, event["at"])
        running.pop(event["request_id"], None)
        if event["status"] == "running":
            running[event["request_id"]] = event["until"]
            now = {rid: until for rid, until in running.items() if until > clock}
            assert len(now) <= RUNNING, (event, clock, now)
            most = max(most, len(now))
    assert most > 1
    accepted = int(pool.sql("SELECT count(*) FROM runtime_record WHERE kind='request'"))
    assert set(load.answers.values()) <= {
        row["key"] for row in rows(pool, "SELECT key FROM runtime_record WHERE kind='request'")
    }
    return {"requests": accepted, "most_running": most}


def split(pool):
    """Layout 2 of the ledger."""
    source = f"{pool.database}:/tmp/runtime"
    subprocess.run(["docker", "cp", str(ROOT / "sql/runtime"), source], check=True)
    scope = pool.sql("SELECT scope FROM runtime_authority")
    for script in ("backfill", "activate"):
        command = f"psql -X -U postgres -v ON_ERROR_STOP=1 -v scope={scope} -f /tmp/runtime/{script}.sql"
        subprocess.run(
            ["docker", "exec", pool.database, *command.split()],
            check=True,
            capture_output=True,
        )


def race(args, layout):
    settings = dict(concurrency=RUNNING, parallel_requests=4, retry_limit=100)
    with scene(args, change=package, **settings) as pool:
        first = pool.start("control")
        if layout == 2:
            crash(first)
            split(pool)
        load = Load(pool, args.seconds)
        for role in ("control", "control", "runtime", "runtime", "runtime"):
            load.start(role)
        print(f"layout {layout}, seed {args.seed}", flush=True)
        work = [
            threading.Thread(target=load.caller, args=(f"{args.seed}/{n}",))
            for n in range(6)
        ]
        work += [
            threading.Thread(target=load.gatekeeper),
            threading.Thread(target=load.reader),
            threading.Thread(target=load.killer, args=(args.seed,)),
        ]
        for thread in work:
            thread.start()
        for thread in work:
            thread.join()
        open_requests = """SELECT count(*) FROM runtime_record WHERE kind='request'
            AND body->>'status' NOT IN ('completed','failed','cancelled')"""
        until(lambda: pool.sql(open_requests) == "0", 240)
        until(
            lambda: (
                pool.sql(
                    "SELECT count(*) FROM runtime_record WHERE kind='archive' AND due IS NOT NULL"
                )
                == "0"
            ),
            240,
        )
        assert not load.faults, load.faults[:3]
        assert load.waits and max(load.waits) < 10, load.waits
        report = invariants(pool, load) | {
            "kills": load.kills,
            "longest_wait_for_the_scope_s": round(max(load.waits), 2),
        }
        print(f"layout {layout}: {report}", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--seconds", type=int, default=60)
    parser.add_argument("--seed", default=uuid.uuid4().hex[:8])
    parser.add_argument("--layout", type=int, choices=[1, 2])
    arguments = parser.parse_args()
    for number in [arguments.layout] if arguments.layout else [1, 2]:
        race(arguments, number)
