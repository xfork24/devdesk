"""AC-16: several Controls and Runtimes work on the same keys. At random they die, and their ways to
the database are cut, silent or slow. Afterwards plain SQL, which shares no code with the services,
looks for anything that must never happen. `--seed` repeats the same faults, not the same timing."""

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

import runtime_invariants
from domain_runtime import ROOT, until
from runtime_clients import SESSIONS, SILENT, SPARE, Line, at, spared
from runtime_invariants_planted import get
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


OPEN = """SELECT count(*) FROM runtime_record WHERE kind='request'
    AND body->>'status' NOT IN ('completed','failed','cancelled')"""
# More than this need not wait for their turn to race for it, and all of it has to end in time.
BACKLOG = 100


class Load:
    """Callers that send everything twice, to two Controls, and never mind an error."""

    def __init__(self, pool, seconds):
        self.pool, self.end = pool, time.monotonic() + seconds
        self.controls, self.runtimes = [], []
        self.sent, self.answers, self.seen = {}, {}, {}
        self.faults, self.kills = [], Counter()
        self.refused, self.rights = 0, 1
        self.waits, self.withdrawn = [], []
        self.trouble = Counter()
        self.lines, self.sessions = [], 0
        self.open = 0
        self.lock = threading.Lock()

    def start(self, role):
        line = Line(at(self.pool.cfg["database"]))
        self.pool.callback(line.close)
        self.lines.append(line)
        with self.lock:
            process = self.pool.start(role, database=line.through(self.pool.cfg["database"]))
            process.url, process.line = self.pool.url, line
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
        dice, mine = random.Random(seed), []
        while self.going():
            if mine and dice.random() < 0.5:
                self.look(dice.choice(mine))
            if self.open > BACKLOG:
                time.sleep(0.2)
                continue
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
                    mine.append(rid)
                    if not add and dice.random() < 0.2:
                        self.call(
                            "cancel", "requester", request_id=rid, command_id=key
                        )
            if key in self.answers:
                self.reuse(key)
            time.sleep(dice.random() * 0.2)

    def reuse(self, key):
        """The same key with another content is somebody's mistake, whoever answers him."""
        try:
            answer = self.call("submit", "requester", request_key=key, input={"title": "other"})
        except AssertionError as error:
            if "idempotency_conflict" in str(error):
                self.refused += 1
        except OSError:
            pass
        else:
            self.faults.append(f"{key} was accepted with another input: {answer}")

    def look(self, rid):
        """What a caller saw a request end with is what everybody sees from then on."""
        with contextlib.suppress(AssertionError, OSError):
            r = self.call("get", "requester", request_id=rid)
            if r["status"] in runtime_invariants.ENDED:
                now = {"status": r["status"], "result": r["result"]}
                if self.seen.setdefault(rid, now) != now:
                    self.faults.append(f"{rid} ended twice: {self.seen[rid]} and {now}")

    def clients(self):
        """What the callers wrote down, for a scan that trusts nobody else."""
        return [
            {"key": key, "id": rid, "input": {"title": self.sent[key]}}
            | self.seen.get(rid, {})
            for key, rid in self.answers.items()
        ]

    def alone(self, method, **params):
        """A call that needs the scope for itself. How long it takes counts whatever it ends with."""
        control = random.choice(self.controls)
        body = {"method": "service." + method, "params": dict(self.pool.scope, **params)}
        start, answered = time.monotonic(), False
        try:
            answer = post(control.url, self.pool.tokens["admin"], "/rpc", body)["result"]
            answered = True
            return answer
        finally:
            took, silent = time.monotonic() - start, control.line.silent(start)
            self.waits.append(
                {"call": method, "took": took, "silent": silent, "answered": answered}
            )

    def gatekeeper(self):
        """Pauses the service for a moment again and again."""
        while self.going():
            for paused in (True, False):
                with contextlib.suppress(AssertionError, OSError):
                    health = self.call("health", "admin")
                    revision = (health["admission"] or {}).get("revision", 0)
                    self.alone(
                        "admission",
                        paused=paused,
                        expected_revision=revision,
                        command_id=uuid.uuid4().hex,
                    )
                time.sleep(0.2)
            self.withdraw()
            time.sleep(2)

    def withdraw(self):
        """AC-06: a right is taken away under the same load, with one command until it is."""
        about = {"principal": "compensator", "role": "compensator", "expected_epoch": self.rights}
        command, first, start = uuid.uuid4().hex, len(self.waits), time.monotonic()
        while self.going():
            with contextlib.suppress(AssertionError, OSError):
                self.rights = self.alone("access.revoke", **about, command_id=command)["epoch"]
                tries = self.waits[first:]
                self.withdrawn.append(
                    {
                        "call": "withdrawn",
                        "took": time.monotonic() - start,
                        "silent": any(t["silent"] for t in tries),
                        "tries": len(tries),
                    }
                )
                return

    def reader(self):
        """In every snapshot the events are 1..n without a gap."""
        while self.going():
            low, high, count, cursor = self.pool.sql(
                """SELECT coalesce(min(e.cursor),1),coalesce(max(e.cursor),0),count(e.cursor),
                   (SELECT cursor FROM runtime_authority) FROM runtime_events e"""
            ).split("|")
            if not (low == "1" and high == count == cursor):
                self.faults.append(f"events {low}..{high}, {count} of {cursor}")
            self.open = int(self.pool.sql(OPEN))
            time.sleep(0.05)

    def killer(self, seed):
        dice = random.Random(seed)
        while self.going():
            time.sleep(1 + 2 * dice.random())
            role = dice.choice(["control", "runtime", "runtime"])
            group = self.controls if role == "control" else self.runtimes
            victim = dice.choice(group)
            if spared(self.pool, victim, self.runtimes):
                self.kills["spared"] += 1
                continue
            crash(victim)
            self.kills[role] += 1
            self.start(role)
            group.remove(victim)

    def weather(self, seed):
        """One process at a time loses its way to the database, or finds it silent or slow."""
        dice = random.Random(f"weather/{seed}")
        while self.going():
            time.sleep(1 + 2 * dice.random())
            for one in self.lines:
                one.forget()
            self.sessions = max(self.sessions, int(self.pool.sql(SESSIONS)))
            line = dice.choice(self.controls + self.runtimes).line
            kind = dice.choice(["cut", "silent", "slow"])
            self.trouble[kind] += 1
            if kind == "cut":
                line.cut()
                continue
            if kind == "silent":
                line.freeze()
            else:
                line.delay = 0.02 + 0.08 * dice.random()
            time.sleep(1 + 5 * dice.random())
            line.thaw()
            line.delay = 0


def longest(waits):
    """With a way to the database that works, and with one that was silent."""
    return {
        kind: round(max((w["took"] for w in waits if w["silent"] == silent), default=0), 2)
        for kind, silent in (("reachable", False), ("silent", True))
    }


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


class Planted:
    """The deployment as it would be with one more thing wrong. Nothing of it is ever committed."""

    def __init__(self, pool, change):
        self.pool, self.change = pool, change

    def sql(self, text):
        return self.pool.sql(f"BEGIN;{self.change};{text};ROLLBACK;")


# Each of them has to stop `invariants` with this message.
PLANTED = {
    "one request per key": """INSERT INTO runtime_record(scope,kind,key,body) SELECT scope,kind,'twin',body
      FROM runtime_record WHERE kind='submission' LIMIT 1""",
    "every request has its key": "DELETE FROM runtime_record WHERE key=(SELECT key FROM runtime_record WHERE kind='submission' LIMIT 1)",
    "revisions follow each other": "DELETE FROM runtime_events WHERE cursor=(SELECT min(cursor) FROM runtime_events WHERE revision=2)",
    "the record is its last event": """UPDATE runtime_record SET body=jsonb_set(body,'{revision}','999')
      WHERE key=(SELECT key FROM runtime_record WHERE kind='request' LIMIT 1)""",
    "one holder at a time": """UPDATE runtime_events SET event=jsonb_set(event,'{epoch}','77')
      WHERE cursor=(SELECT max(cursor) FROM runtime_events WHERE event->>'type'='request.completed')""",
    "each addition counts once": """UPDATE runtime_record SET body=jsonb_set(body,'{data,amount}','0')
      WHERE kind='entity'""",
    "additions end well": """INSERT INTO runtime_record(scope,kind,key,body) SELECT scope,kind,'ghost',
      body||'{"status":"failed"}' FROM runtime_record WHERE kind='request' AND body#>>'{input,title}' LIKE 'add %' LIMIT 1;
      INSERT INTO runtime_record(scope,kind,key,body) SELECT scope,kind,'ghost','{"receipt":{"request_id":"ghost"}}'
      FROM runtime_record WHERE kind='submission' LIMIT 1""",
    "the counters are what the records say": "UPDATE runtime_tally SET bytes=bytes+1",
}


def prove(pool, load):
    """The checks above say so when it is wrong. Otherwise their silence means nothing."""
    for name, change in PLANTED.items():
        try:
            invariants(Planted(pool, change), load)
        except AssertionError as error:
            assert name in str(error), (name, error)
        else:
            raise AssertionError(f"nobody noticed: {name}")
    return len(PLANTED)


def scanned(pool, load, args, layout):
    """I1 to I11 from outside, with what the callers wrote down and the whole feed."""
    scope = pool.sql("SELECT scope FROM runtime_authority")
    pool.url = load.controls[0].url
    facts = runtime_invariants.load(
        pool.sql,
        store={k: pool.cfg[k] for k in ("bucket", "access", "secret")},
        clients=load.clients(),
        feeds={scope: runtime_invariants.follow(pool, get)},
    )
    found = runtime_invariants.violations(facts)
    size = runtime_invariants.counted(facts)
    kept = {"seed": args.seed, "seconds": args.seconds, "looked_at": size, "violations": found}
    (args.out / f"invariants-{layout}.json").write_text(json.dumps(kept, indent=1))
    assert not found, found
    assert size["clients"] and size["feed"] == size["events"] and size["objects"], size
    return size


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


def ended(pool):
    """Everything accepted comes to its end. What does not is shown."""
    before, begun = int(pool.sql(OPEN)), time.monotonic()
    try:
        until(lambda: pool.sql(OPEN) == "0", 240)
    except AssertionError:
        left = rows(
            pool,
            """SELECT body->>'status' status,body->>'pending' pending,body->'error'->>'code' error,
                 due IS NULL AS without_a_time,count(*),min(body->>'id') one
               FROM runtime_record WHERE kind='request'
               AND body->>'status' NOT IN ('completed','failed','cancelled') GROUP BY 1,2,3,4""",
        )
        print(f"{before} were open {time.monotonic() - begun:.0f}s ago, now {left}", flush=True)
        raise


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
            threading.Thread(target=load.weather, args=(args.seed,)),
        ]
        for thread in work:
            thread.start()
        for thread in work:
            thread.join()
        ended(pool)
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
        # A Control whose way to the database is silent gives a call up later. This case has no
        # limit for a right that needs several calls then, because each of them has its own.
        limits = [(one, SILENT + SPARE if one["silent"] else 10) for one in load.waits]
        limits += [(one, 10) for one in load.withdrawn if not one["silent"]]
        late = [one for one, limit in limits if one["took"] >= limit]
        assert load.waits and load.withdrawn and not late, late
        assert load.kills["control"] and load.kills["runtime"], load.kills
        assert load.refused and load.rights > 1, (load.refused, load.rights)
        report = invariants(pool, load) | {
            "kills": load.kills,
            "network": load.trouble,
            "most_sessions": load.sessions,
            "same_key_other_input_refused": load.refused,
            "rights_withdrawn": load.rights - 1,
            "calls_for_the_scope": len(load.waits),
            "not_answered": sum(not one["answered"] for one in load.waits),
            "longest_wait_for_the_scope_s": longest(load.waits),
            "longest_until_a_right_was_withdrawn_s": longest(load.withdrawn),
            "planted_and_found": prove(pool, load),
            "scan": scanned(pool, load, args, layout),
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
