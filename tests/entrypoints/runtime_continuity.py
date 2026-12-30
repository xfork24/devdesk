"""A request keeps going while its worker, its database or its neighbours have trouble."""

import json
import signal
import subprocess
import threading
import time
import urllib.error
import urllib.request

from domain_runtime import ROOT, until
from runtime_pool import stop
from runtime_saga_faults import Proxy
from runtime_scenes import main, scene


def started(pool, rid):
    return [e for e in pool.timeline(rid) if e["type"] == "request.started"]


def undisturbed(pool, rid):
    """One worker held the request from its claim to its end."""
    row = pool.settled(rid)
    assert row["status"] == "completed", row
    stored = pool.row(rid)
    assert stored["epoch"] == 1 and not stored.get("lease_losses_total"), stored
    assert len(started(pool, rid)) == 1, pool.timeline(rid)
    return row


def heartbeat(args):
    """AC-04: the lock everyone needs is held for 5.6 seconds of a lease of 9."""
    with scene(args, lease_ms=9000) as pool:
        pool.start("control")
        pool.start("runtime")
        rid = pool.submit("slow 13000")
        until(lambda: pool.row(rid)["status"] == "running")
        pool.start("runtime")
        first = pool.row(rid)["until"]
        until(lambda: pool.row(rid)["until"] != first)
        pool.sql("BEGIN; SELECT 1 FROM runtime_authority FOR UPDATE;"
                 "SELECT pg_sleep(5.6); COMMIT;")
        undisturbed(pool, rid)


def takeover(args):
    """AC-03: a worker that lost its right ends the handler it was waiting for."""
    with scene(args, lease_ms=3000) as pool:
        pool.start("control")
        pool.start("runtime")
        rid = pool.submit("slow 14000")
        until(lambda: pool.row(rid)["status"] == "running")
        node = pool.row(rid)["node"]
        pool.edit(
            f"""UPDATE runtime_record SET body=body||'{{"node":"other"}}'
                WHERE kind='request' AND key='{rid}'"""
        )
        log = pool.out / f"{node.rsplit('-', 5)[0]}.log"
        began = time.monotonic()
        until(lambda: "request.interrupted" in log.read_text(), 10)
        assert time.monotonic() - began < 5, "the handler ran on without a right"


def disconnected(args):
    """AK-05: the database goes away before a commit, after one, and during external work."""
    with scene(args, lease_ms=15000) as pool:
        proxy = Proxy(pool)
        pool.start("control")
        pool.cfg["database"], direct = proxy.dsn, pool.cfg["database"]
        pool.start("runtime")
        pool.cfg["database"] = direct
        for before in (True, False):
            proxy.arm("request.completed", before=before)
            rid = pool.submit("steps 2")
            undisturbed(pool, rid)
            proxy.landed()
        # Claiming is a commit too: its answer is lost, the claim is not.
        proxy.arm("request.started")
        undisturbed(pool, pool.submit("plain claim"))
        proxy.landed()


def receipts(args):
    """AK-05: the external result outlives a database that is away for a while."""
    with scene(args, lease_ms=15000) as pool:
        proxy = Proxy(pool)
        pool.start("control")
        pool.cfg["database"], direct = proxy.dsn, pool.cfg["database"]
        pool.start("runtime")
        pool.cfg["database"] = direct
        (pool.sdk / "delay").write_text("2")
        file = pool.upload()
        for count, phase in enumerate(["ocr.binding", "external_fact"], 1):
            rid = pool.submit("read", files=[file])
            until(lambda count=count: pool.calls() == count)
            # The next write of this kind is the one that keeps the result.
            proxy.arm(phase, before=True)
            row = undisturbed(pool, rid)
            proxy.landed()
            assert row["result"]["text"] == "读数 42", row
            assert pool.calls() == count, "the processor ran twice"


DISPLACE = """
CREATE FUNCTION displace() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
  UPDATE runtime_record SET body=body||'{"node":"other","until":0}',due=0
  WHERE scope=NEW.scope AND kind='request' AND body->>'status'='running';
  RETURN NULL;
END $$;
CREATE TRIGGER displace AFTER INSERT OR UPDATE ON runtime_record FOR EACH ROW
WHEN (NEW.kind='ocr.binding' AND NEW.body ? 'receipt') EXECUTE FUNCTION displace()"""


def successor(args):
    """The right is lost after the external work. The next owner uses its result."""
    with scene(args) as pool:
        pool.start("control")
        pool.sql(DISPLACE)
        pool.start("runtime")
        rid = pool.submit("read", files=[pool.upload()])
        row = pool.settled(rid)
        assert row["status"] == "completed", row
        assert row["result"]["text"] == "读数 42", row
        assert pool.row(rid)["epoch"] == 2 and pool.calls() == 1, pool.row(rid)
        fact = json.loads(
            pool.sql("SELECT body FROM runtime_record WHERE kind='external_fact'")
        )
        assert (fact["epoch"], fact["reverified"]["epoch"]) == (1, 2), fact


def restart(args):
    """AH-02: SIGTERM gives back what a Runtime holds; a Control leaves without a failed call."""
    with scene(args, lease_ms=60000, stop_drain_ms=2000) as pool:
        pool.start("control")
        worker = pool.start("runtime")
        rid = pool.submit("slow 4000")
        until(lambda: pool.row(rid)["status"] == "running")
        time.sleep(1)
        began = time.monotonic()
        worker.send_signal(signal.SIGTERM)
        assert worker.wait(45) == 0
        assert 1 < time.monotonic() - began < 20, "the running step was not finished"
        undisturbed(pool, rid)
        # Between two steps the request changes hands at once, without waiting a minute.
        worker = pool.start("runtime")
        rid = pool.submit("steps 400")
        until(lambda: pool.row(rid).get("step", 0) > 3)
        stop(worker)
        held = pool.row(rid)
        assert held["status"] == "queued" and held["step"] < 400, held
        assert "request.released" in [e["type"] for e in pool.timeline(rid)]
        pool.start("runtime")
        assert pool.settled(rid)["status"] == "completed"
        assert not pool.row(rid).get("lease_losses_total")
        controls(pool)


def controls(pool):
    """A caller that moves on when a Control stops being ready sees no failed call."""
    old = pool.url
    process = next(p for p in pool.processes if p.role == "control")
    pool.start("control")
    urls, failures, done = [old, pool.url], [], threading.Event()

    def ready(url):
        try:
            return urllib.request.urlopen(url + "/health", timeout=2).status == 200
        except (urllib.error.URLError, OSError):
            return False

    def probe():
        while not done.is_set():
            chosen = next((u for u in urls if ready(u)), None)
            try:
                body = {"method": "service.health", "params": pool.scope}
                request = urllib.request.Request(
                    chosen + "/rpc",
                    data=json.dumps(body).encode(),
                    headers={
                        "Authorization": "Bearer " + pool.tokens["admin"],
                        "Content-Type": "application/json",
                    },
                )
                urllib.request.urlopen(request, timeout=10).read()
            except (OSError, TypeError) as error:
                failures.append(repr(error))
            time.sleep(0.02)

    caller = threading.Thread(target=probe, daemon=True)
    caller.start()
    time.sleep(1)
    process.terminate()
    assert process.wait(45) == 0
    time.sleep(1)
    done.set()
    caller.join(30)
    assert not failures, failures


def rolling(args):
    """AH-02: every Runtime and every Control is replaced while requests keep arriving."""
    # An expired lease would take longer than any request here may last.
    with scene(args, lease_ms=120000, stop_drain_ms=2000) as pool:
        controls = []
        for _ in range(2):
            process = pool.start("control")
            controls.append((process, pool.url))
        workers = [pool.start("runtime") for _ in range(3)]
        failures, asked, done = [], [], threading.Event()

        def ready(url):
            try:
                return urllib.request.urlopen(url + "/health", timeout=2).status == 200
            except (urllib.error.URLError, OSError):
                return False

        def submitter(verb):
            index = 0
            while not done.is_set():
                index += 1
                key = f"{verb.split()[0]}-{index}"
                body = {"method": "service.submit", "params": {
                    **pool.scope, "input": {"title": verb}, "request_key": key}}
                url = next((u for _, u in list(controls) if ready(u)), "http://nobody.invalid")
                request = urllib.request.Request(url + "/rpc", data=json.dumps(body).encode(), headers={
                    "Authorization": "Bearer " + pool.tokens["requester"], "Content-Type": "application/json"})
                try:
                    answer = json.loads(urllib.request.urlopen(request, timeout=10).read())
                    asked.append((answer["result"]["request_id"], time.monotonic()))
                except (OSError, KeyError) as error:
                    failures.append(repr(error))
                done.wait(0.4)

        callers = [threading.Thread(target=submitter, args=(verb,), daemon=True) for verb in ("steps 30", "slow 900")]
        for caller in callers:
            caller.start()
        until(lambda: len(asked) > 4)
        for old in workers:
            pool.start("runtime")
            old.send_signal(signal.SIGTERM)
            assert old.wait(45) == 0
        for _ in range(2):
            fresh = pool.start("control")
            controls.append((fresh, pool.url))
            old, _url = controls.pop(0)
            old.send_signal(signal.SIGTERM)
            assert old.wait(45) == 0
        until(lambda count=len(asked): len(asked) > count + 4)
        done.set()
        for caller in callers:
            caller.join(30)
        assert not failures, failures
        assert len(asked) > 20 and len({rid for rid, _ in asked}) == len(asked), len(asked)
        for rid, _ in asked:
            row = pool.settled(rid)
            assert row["status"] == "completed", row
            assert not pool.row(rid).get("lease_losses_total"), pool.row(rid)
        released = sum(e["type"] == "request.released" for rid, _ in asked for e in pool.timeline(rid))
        print(f"{len(asked)} requests, {released} handed over, no failed call", flush=True)


def answers(args):
    """A caller whose submission got no answer asks again with the same key."""
    with scene(args, queue_limit=1) as pool:
        proxy = Proxy(pool)
        direct, pool.cfg["database"] = pool.cfg["database"], proxy.dsn
        pool.start("control")
        pool.cfg["database"] = direct

        def submit(key, title="plain", attempts=1):
            """The published client, in its own process as a business system runs it."""
            settings = dict(
                baseUrl=pool.url,
                token=pool.tokens["requester"],
                scope=pool.scope,
                retry={"attempts": attempts},
            )
            params = {"input": {"title": title}, "request_key": key}
            answer = subprocess.run(
                ["node", str(ROOT / "tests/entrypoints/runtime_answers.mjs")],
                input=json.dumps({"settings": settings, "params": params}),
                text=True,
                capture_output=True,
                check=True,
            )
            return json.loads(answer.stdout)

        count = "SELECT count(*) FROM runtime_record WHERE kind='request'"
        # The commit landed and its acknowledgement did not.
        proxy.arm("submission")
        lost = submit("acknowledgement")
        proxy.landed()
        assert (lost["code"], lost["status"]) == ("commit_unknown", 503), lost
        assert lost["data"]["outcome"] == "unknown", lost
        assert "request_key" in lost["message"], lost
        found = submit("acknowledgement")
        assert found["result"]["request_id"] == pool.sql(
            "SELECT key FROM runtime_record WHERE kind='request'"
        )
        full = submit("next")
        assert (full["code"], full["status"]) == ("queue_full", 429), full
        assert full["data"]["outcome"] == "not_applied", full
        # Room comes back while the client waits.
        asked = []
        caller = threading.Thread(
            target=lambda: asked.append(submit("next", attempts=12))
        )
        caller.start()
        pool.start("runtime")
        caller.join(60)
        assert pool.settled(asked[0]["result"]["request_id"])["status"] == "completed"
        # The write was cut off before its commit; one call of the client gets through.
        proxy.arm("submission", before=True)
        again = submit("interrupted", attempts=4)
        proxy.landed()
        assert pool.settled(again["result"]["request_id"])["status"] == "completed"
        assert submit("interrupted") == again
        assert pool.sql(count) == "3"


CASES = {
    "heartbeat": heartbeat,
    "takeover": takeover,
    "disconnected": disconnected,
    "receipts": receipts,
    "successor": successor,
    "restart": restart,
    "rolling": rolling,
    "answers": answers,
}

if __name__ == "__main__":
    main(__doc__, CASES)
