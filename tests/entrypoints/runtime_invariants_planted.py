"""The checks I1 to I11 of runtime_invariants.py report what they are there for.

A deployment does real work: an order that completes, one that is cancelled and paid back, one that
waits for its approval, and a request of a second tenant. Every check accepts that. Then one thing at
a time is made wrong where it is stored: in a transaction of the database that is rolled back, in a
copy of the ledger of a target, in the bytes of the object store, or in what a client wrote down.
"""

import contextlib
import json
import sqlite3
import subprocess
import urllib.request

import runtime_invariants as inv
from domain_runtime import until
from runtime_pool import post
from runtime_saga import Order, deployment, patient, unhurried
from runtime_saga_contract import split
from runtime_saga_scenes import cancel
from runtime_scenes import main
from runtime_transactions_http import uid

TARGETS = ("bank", "stock", "sales")


def get(url, token):
    head = {"Authorization": "Bearer " + token}
    with urllib.request.urlopen(urllib.request.Request(url, headers=head), timeout=20) as answer:
        return json.load(answer)


def reader(pool):
    """Asks with the token of this deployment. A refusal is None."""

    def ask(method, rid):
        body = {"method": "service." + method, "params": dict(pool.scope, request_id=rid)}
        with contextlib.suppress(AssertionError):
            return post(pool.url, pool.tokens["admin"], "/rpc", body)["result"]

    return ask


class Work:
    """The deployment with its orders, and a scan of it."""

    def __init__(self, pool):
        self.pool, self.sql = pool, inv.psql(pool.database)
        done = Order(pool)
        for action in ("reserve", "charge", "record", "confirm"):
            done.approve(action)
        done.result("completed")
        back = Order(pool)
        for action in ("reserve", "charge"):
            back.approve(action)
        back.wait()
        cancel(back)
        for action in ("refund", "refund", "release"):
            back.approve(action)
        back.result("cancelled")
        waits = Order(pool)
        waits.approve("reserve")
        waits.wait()
        self.done, self.back, self.waits = done, back, waits
        for order in (done, back):
            until(lambda o=order: pool.rpc("archive", "admin", request_id=o.actor.id, metadata_only=True).get("sha256"))
        self.clients = [
            {"key": o.request_key, "id": o.actor.id, "input": o.data}
            | {k: o.snapshot()[k] for k in ("status", "result")}
            for o in (done, back, waits)
        ]
        self.scope = self.sql("SELECT scope FROM runtime_record WHERE kind='request' LIMIT 1")
        self.ids = [c["id"] for c in self.clients]

    def files(self):
        return {name: self.pool.root / name / "target.db" for name in TARGETS}

    def scan(self, plant="", **changes):
        given = {
            "targets": self.files(),
            "store": {k: self.pool.cfg[k] for k in ("bucket", "access", "secret")},
            "clients": self.clients,
            "feeds": {self.scope: inv.follow(self.pool, get)},
            "handling": {self.waits.actor.id: self.waits.snapshot()},
        }
        return inv.load(self.sql, plant=plant, **(given | changes))


def request(rid, change):
    return f"UPDATE runtime_record SET body={change} WHERE kind='request' AND key='{rid}'"


def event(rid, kind, change):
    """Changes the last event of this kind, which the ledger itself would never do."""
    where = f"request_id='{rid}' AND event->>'type'='{kind}'"
    return (
        f"UPDATE runtime_events SET {change} WHERE {where} AND revision=(SELECT max(revision) FROM "
        f"runtime_events WHERE {where})"
    )


def again(rid, status):
    """One more event after the last one of the request."""
    return f"""INSERT INTO runtime_events(scope,cursor,request_id,revision,event,checkpoint,owner)
      SELECT e.scope,a.cursor+1,request_id,revision+1,event||jsonb_build_object('cursor',a.cursor+1,
        'revision',revision+1,'status','{status}','type','request.{status}','epoch',(event->>'epoch')::int),
        jsonb_build_object('status','{status}'),e.owner
      FROM runtime_events e JOIN runtime_authority a USING(scope) WHERE request_id='{rid}'
      ORDER BY revision DESC LIMIT 1;
      UPDATE runtime_authority SET cursor=cursor+1"""


def ledger_edit(work, bucket, key, change):
    """Replaces fields of one entry of the business ledger, in either layout."""
    if work.sql("SELECT max(ledger_format) FROM runtime_authority") == "2":
        return f"UPDATE runtime_fact SET body=body||'{change}' WHERE bucket='{bucket}' AND key='{key}'"
    path = "{" + bucket + "," + key + "}"
    return (
        f"UPDATE runtime_record SET body=jsonb_set(body,'{path}',(body#>'{path}')||'{change}') "
        "WHERE kind='meta' AND key='transactions'"
    )


def databases(work):
    done, waits = work.done.actor.id, work.waits.actor.id
    charge = work.back.approvals["charge"][0]
    refund = work.back.approvals["refund"][1]
    return {
        "I1 a second key for one request": (
            "I1",
            f"""INSERT INTO runtime_record(scope,kind,key,body) SELECT scope,kind,'again',body
              FROM runtime_record WHERE kind='submission' AND body#>>'{{receipt,request_id}}'='{done}'""",
        ),
        "I1 a request without a key": (
            "I1",
            f"DELETE FROM runtime_record WHERE kind='submission' AND body#>>'{{receipt,request_id}}'='{done}'",
        ),
        "I2 a second end": ("I2", again(done, "failed")),
        "I2 another result afterwards": ("I2", request(done, """jsonb_set(body,'{result}','{"order":"x"}')""")),
        "I3 a commit of an old epoch": (
            "I3",
            event(done, "saga.observed", "event=jsonb_set(event,'{epoch}','1')"),
        ),
        "I3 one step twice": (
            "I3",
            event(done, "request.completed", "event=jsonb_set(event,'{step}',to_jsonb((event->>'step')::int+1))"),
        ),
        "I3 a claim during a valid lease": (
            "I3",
            f"""UPDATE runtime_events SET event=jsonb_set(event,'{{status}}','"running"'),
              checkpoint=CASE WHEN base IS NULL THEN jsonb_set(checkpoint,'{{until}}','9999999999999')
                ELSE jsonb_set(checkpoint,'{{s,until}}','9999999999999') END
              WHERE request_id='{done}' AND revision=(SELECT max(revision)-1 FROM runtime_events
                WHERE request_id='{done}' AND event->>'type'='request.started')""",
        ),
        "I5 more in flight than was taken": (
            "I5",
            ledger_edit(work, "operations", refund, '{"stage":"sent"}')
            + ";"
            + ledger_edit(work, "operations", charge, '{"applied":9000}'),
        ),
        "I8 an event is missing": (
            "I8",
            f"DELETE FROM runtime_events WHERE request_id='{done}' AND event->>'type'='saga.permit'",
        ),
        "I8 an event says another status": (
            "I8",
            event(done, "saga.observed", "event=jsonb_set(event,'{status}','\"blocked\"')"),
        ),
        "I9 a file that is not kept": (
            "I9",
            request(done, f"""jsonb_set(body,'{{files}}','[{{"kind":"final","reference":{{"sha256":"{'0' * 64}"}}}}]')"""),
        ),
        "I11 no next step": ("I11", request(waits, "body-'saga_next'")),
        "I11 no owner": ("I11", request(waits, "body#-'{saga_next,owner}'")),
        "I11 a wait for nothing": ("I11", request(waits, "body||'{\"status\":\"waiting_interaction\"}'")),
        "I11 no reason at all": ("I11", request(waits, "(body-'saga_order')||'{\"error\":null,\"pending\":null}'")),
    }


def targets(work):
    order, back = work.done, work.back
    charge = order.approvals["charge"][0]
    gone = back.approvals["charge"][0]
    copied = "INSERT INTO postings SELECT 'twin','r2',digest,action,subject,units,original,result FROM postings WHERE key='{}'"
    return {
        "I4 the same charge twice": ("I4", "bank", copied.format(charge)),
        "I4 less was posted than the ledger says": ("I4", "bank", f"UPDATE postings SET units=9999 WHERE key='{charge}'"),
        "I5 too much went back": (
            "I5",
            "bank",
            f"INSERT INTO postings SELECT 'more','r3',digest,'refund',subject,1,(SELECT receipt FROM postings WHERE key='{gone}'),result FROM postings WHERE key='{gone}'",
        ),
        "I5 negative stock": ("I5", "stock", "PRAGMA ignore_check_constraints=1; UPDATE slots SET qty=-1 WHERE item='A'"),
        "I5 a reservation nobody ends": (
            "I5",
            "stock",
            f"UPDATE holds SET state='held',until_ms=9999999999999 WHERE subject='{order.order}'",
        ),
        "I7 one permit, two calls": ("I7", "bank", f"INSERT INTO arrival SELECT * FROM arrival WHERE key='{charge}'"),
        "I7 a call before its permit": ("I7", "bank", f"UPDATE arrival SET at=at-60000 WHERE key='{charge}'"),
        "I7 a call of an attempt nobody allowed": (
            "I7",
            "bank",
            f"INSERT INTO arrival SELECT key,2,action,op,at FROM arrival WHERE key='{charge}'",
        ),
    }


def twins(work):
    """Two valid entries under two approved keys: the target alone shows that the sale was paid twice."""
    first, second = (o.approvals["charge"][0] for o in (work.done, work.back))
    return f"""UPDATE postings SET subject=(SELECT subject FROM postings WHERE key='{first}') WHERE key='{second}';
      DELETE FROM postings WHERE action='refund'"""


@contextlib.contextmanager
def copied(work, name, change):
    """The scan reads a copy of this target in which something is wrong."""
    path = work.pool.root / f"planted-{uid()}.db"
    with contextlib.closing(sqlite3.connect(work.files()[name])) as source, contextlib.closing(sqlite3.connect(path)) as copy:
        source.backup(copy)
        copy.executescript(change)
        copy.commit()
    yield work.files() | {name: path}
    path.unlink()


def put(work, path, raw):
    cfg = work.pool.cfg
    command = ["curl", "-qfsS", "--user", f"{cfg['access']}:{cfg['secret']}", "--aws-sigv4", "aws:amz:us-east-1:s3"]
    subprocess.run([*command, "-X", "PUT", "--data-binary", "@-", f"{cfg['bucket']}/{path}"], input=raw, check=True)


def clients(work):
    first, *rest = work.clients
    other = uid()
    return {
        "I1 one key, two answers": ("I1", [first, first | {"id": rest[0]["id"], "input": rest[0]["input"], "status": rest[0]["status"], "result": rest[0]["result"]}, *rest]),
        "I1 one key, two inputs": ("I1", [first, first | {"input": {"order": "x"}}, *rest]),
        "I6 a confirmed request is gone": ("I6", [first | {"id": other, "key": other}, *work.clients]),
        "I6 a confirmed input changed": ("I6", [first | {"input": first["input"] | {"amount": 1}}, *rest]),
        "I6 a seen result changed": ("I6", [first | {"result": {"order": "x"}}, *rest]),
    }


def prove(work, tenant):
    clean = work.scan(visits=tenant["good"])
    assert not inv.violations(clean), inv.violations(clean)
    size = inv.counted(clean)
    # A scan that found nothing to look at would accept everything.
    assert all(size.values()), size
    found = {"clean": size}

    def seen(name, check, facts):
        wrong = inv.violations(facts)
        assert check in wrong, f"{name}: {check} says nothing, only {wrong}"
        found[name] = {"check": check, "said": wrong[check][:2], "also": sorted(set(wrong) - {check})}
        print(f"  {name}: {wrong[check][0]}", flush=True)

    for name, (check, plant) in databases(work).items():
        seen(name, check, work.scan(plant))
    for name, (check, target, change) in targets(work).items():
        with copied(work, target, change) as files:
            seen(name, check, work.scan(targets=files))
    with copied(work, "bank", twins(work)) as files:
        seen("I4 one sale paid under two approved keys", "I4", work.scan(targets=files))
    for name, (check, said) in clients(work).items():
        seen(name, check, work.scan(clients=said))
    feed = clean["feeds"][work.scope]
    for name, items in {
        "I8 the subscriber missed one": feed[:4] + feed[5:],
        "I8 the subscriber got one twice": feed[:4] + feed[3:],
    }.items():
        seen(name, "I8", work.scan(feeds={work.scope: items}))
    path, raw = next((p, r) for p, r in clean["bytes"].items())
    put(work, path, b"damaged" + raw)
    seen("I9 the bytes changed in the store", "I9", work.scan())
    put(work, path, raw)
    lost = work.scan()
    lost["bytes"][path] = None
    seen("I9 an object is gone", "I9", lost)
    seen("I10 the data of somebody else", "I10", work.scan(visits=tenant["bad"]))
    silent = work.waits.snapshot() | {"handling": {"code": "approval_required", "actions": []}}
    seen("I11 nobody is told what to do", "I11", work.scan(handling={work.waits.actor.id: silent}))
    # Nothing of what was planted is still there.
    after = inv.violations(work.scan(visits=tenant["good"]))
    assert not after, after
    assert {v["check"] for k, v in found.items() if k != "clean"} == set(inv.CHECKS)
    return found


def layout(number):
    def case(args):
        with deployment(args, change=patient, declared=unhurried()) as pool:
            pool.reset()
            work = Work(pool)
            if number == 2:
                split(pool, work.waits.actor.id)
            found = prove(work, tenant_of(work))
            (args.out / f"planted-{number}.json").write_text(json.dumps(found, indent=1, ensure_ascii=False))

    return case


def tenant_of(work):
    """Requests of another deployment: the token of one is no right in the other."""
    pool = work.pool
    stranger = dict(pool.cfg["tokens"])
    alien = uid()
    ask = reader(pool)

    def foreign(method, rid):
        body = {"method": "service." + method, "params": dict(pool.scope, request_id=rid)}
        with contextlib.suppress(AssertionError):
            return post(pool.url, alien, "/rpc", body)["result"]

    assert alien not in stranger
    good = inv.visit({"alpha": (ask, work.ids[:1]), "beta": (foreign, [])})
    bad = inv.visit({"alpha": (ask, work.ids[:1]), "beta": (ask, [])})
    return {"good": good, "bad": bad}


if __name__ == "__main__":
    main(__doc__, {"layout1": layout(1), "layout2": layout(2)})
