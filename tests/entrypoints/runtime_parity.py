"""AK-01 and AK-10: one signed package on both hosts, compared step by step.

What has to happen is written by hand in tests/fixtures/parity/expected.json. Each host is compared
with that table, not with the other one, so a wrong rule that both share is found as well. Afterwards
`preflight --replay` decides the recorded requests of the cluster again, with nothing left running.
"""

import contextlib
import json
import os
import shlex
import subprocess
import time
import uuid
from io import BytesIO
from pathlib import Path
from urllib.error import HTTPError

import runtime_replay as replays
import runtime_saga as saga
import runtime_saga_orders as sagas
import runtime_states as states
import runtime_tools_kit as tools
import runtime_traces as traces
from domain_runtime import ROOT
from domain_services import Client, External, activate, grants, rejected, start, stop, wait
from openpyxl import load_workbook
from runtime_pictures import picture
from runtime_scenes import PROCESSOR, main, scene
from runtime_semantics import stateful

FIXTURE = ROOT / "tests/fixtures/parity"
TABLE = json.loads((FIXTURE / "expected.json").read_text())
CHILD = "intake-register.checker"
ENDED = ("completed", "failed", "cancelled")
SAME = (
    *("complete", "refused", "person", "computing", "dispatched", "recovered", "undeclared", "workbook"),
    *("one_of_three_fails", "needed_child_fails", "refused_after_child", "failed_child_adopted"),
)
STRICT = ("confirmed", "withdrawn", "silent", "file", "denied")


def package(directory, manifest):
    stateful(directory, manifest)
    service = manifest["services"][0]
    states.declare(service)
    service["materials"] = [*service.get("materials", []), "workbook"]
    service["interactions"] = [{"role": "reviewer", "actions": ["confirm", "reject"]}]
    service["dependencies"] = [{"service": CHILD, "version": 1}]
    title = {"title": {"type": "string"}}
    manifest["services"].append(
        {
            "id": CHILD,
            "title": "检查标题",
            "version": 1,
            "modes": ["none"],
            "handler": CHILD,
            "internal": True,
            "input_schema": {
                "type": "object",
                "required": ["title"],
                "additionalProperties": False,
                "properties": title,
            },
        }
    )
    manifest["runtime"]["handlers"][CHILD] = {}
    with (directory / "runtime/worker.mjs").open("a") as worker:
        worker.write((FIXTURE / "worker.mjs").read_text())


class Cluster:
    name = "cluster"

    def __init__(self, pool, *people):
        self.pool, self.people = pool, people
        self.orders = states.Cluster(pool)

    def trace(self, rid):
        rows = replays.history(self.pool, rid)
        return traces.cluster(rows), rows

    def file(self, name, rid):
        """Its history in every form, to be decided again when the cluster is gone."""
        replays.file(self.pool, name, rid)

    def writes(self):
        """How often the state of the service was written."""
        query = """SELECT coalesce(sum((body->>'revision')::int),0) FROM runtime_record
                   WHERE kind='entity'"""
        return int(saga.pool_sql(self.pool, query))

    def postings(self, order):
        """What the ledger says was carried out for an order, and how much of it was taken back."""
        query = "SELECT body FROM runtime_record WHERE kind='meta' AND key='transactions'"
        ledger = json.loads(saga.pool_sql(self.pool, query) or "{}")
        rows = [op for op in ledger.get("operations", {}).values()]
        mine = [r for r in rows if r["spec"]["payload"].get("order") == order]
        done = [r for r in mine if r["stage"] == "applied"]
        undone = [r for r in done if r["spec"].get("reverse")]
        return [len(done) - len(undone), len(undone)]


class Development:
    name = "development"

    def __init__(self, admin, target, root, *people):
        self.people, self.root = people, root
        self.orders = states.Development(admin, target)
        self.ledger = traces.Ledger(root)

    def trace(self, rid):
        rows, children = self.ledger.events(rid), self.ledger.children(rid)
        found = traces.development(rows, self.ledger.request(rid), children)
        return found, {"events": rows, "children": children}

    def file(self, name, rid):
        """A development Host has no replay: it does not keep the checkpoints of the past."""

    def _projects(self, query):
        for path in self.root.rglob("project.sqlite3"):
            yield from self.ledger.query(query, path=path)

    def writes(self):
        query = "SELECT version FROM governance_records WHERE type='domain_entity'"
        return sum(version for (version,) in self._projects(query))

    def postings(self, order):
        query = "SELECT value FROM extension_state WHERE value LIKE '%\"groups\"%'"
        found = [0, 0]
        for (value,) in self._projects(query):
            for group in json.loads(value).get("groups", {}).values():
                if order in group["receipt"]["changes"]:
                    found[0] += 1
                    found[1] += group.get("rollback") is not None
        return found


def submit(client, title, mode="interactive", **extra):
    files = extra.pop("files", [])
    args = {
        "request_key": uuid.uuid4().hex,
        "input": {"title": title, **extra},
        "interaction_mode": mode,
        "files": files,
    }
    return client.rpc("submit", **args)["request_id"], args


def answer(client, rid, action="confirm"):
    question = client.rpc("get", request_id=rid)["interaction"]
    return client.rpc(
        "respond",
        command_id=uuid.uuid4().hex,
        request_id=rid,
        interaction_id=question["interaction_id"],
        revision=question["revision"],
        action=action,
        answer={},
    )


def damaged(client):
    """Both hosts judge a picture by its content: cut short or under a false name it is refused."""
    whole = picture()
    for name, content in (("meter.png", whole[:-20]), ("meter.jpg", whole), ("meter.png", b"abc")):
        try:
            client.upload(name, content, str(uuid.uuid4()))
        except HTTPError as error:
            code = json.load(error)["error"]["data"]["code"]
        except ValueError as error:
            code = error.args[0]["data"]["code"]
        else:
            raise AssertionError(f"{name} was accepted with {len(content)} bytes")
        assert code == "invalid_material", code


def complete(side):
    """Computing, a recognition, state, a private child, a person and a file. Nobody else reads,
    answers or repeats the request with another content."""
    alice, editor, bob = side.people
    damaged(alice)
    item = alice.upload("meter.png", picture(), str(uuid.uuid4()))["file_id"]
    rid, args = submit(alice, "full meter", files=[item])
    assert alice.rpc("submit", **args)["request_id"] == rid
    wait(alice, rid, ["waiting_interaction"])
    rejected(lambda: bob.rpc("get", request_id=rid))
    rejected(lambda: answer(alice, rid))
    rejected(lambda: alice.rpc("submit", **{**args, "input": {"title": "other"}}))
    answer(editor, rid)
    wait(alice, rid, ENDED)
    return rid


def decided(side):
    alice, editor, _ = side.people
    rid, _ = submit(alice, "decide")
    wait(alice, rid, ["waiting_interaction"])
    answer(editor, rid, "reject")
    wait(alice, rid, ENDED)
    return rid


def cancelled(title, status):
    def work(side):
        alice = side.people[0]
        rid, _ = submit(alice, title)
        wait(alice, rid, [status])
        states.take_back(alice, rid)
        wait(alice, rid, ENDED)
        return rid

    return work


def dispatched(side):
    alice = side.people[0]
    order, limit = uuid.uuid4().hex, int(time.time() * 1000) + 600_000
    rid, _ = submit(alice, "order", order=order, deadline=limit)
    wait(alice, rid, ["blocked"])
    side.orders.apply(rid, order)
    wait(alice, rid, ["waiting_interaction"])
    assert side.postings(order) == [1, 0]
    states.take_back(alice, rid)
    time.sleep(1)
    assert alice.rpc("get", request_id=rid)["status"] == "cancelling"
    side.orders.undo(rid)
    wait(alice, rid, ENDED)
    side.order = order
    return rid


def recovered(side):
    """The first attempt is over after 15 seconds, the second one finds the time come."""
    alice = side.people[0]
    rid, _ = submit(alice, f"until {int(time.time() * 1000) + 25_000}", "none")
    wait(alice, rid, ENDED, 120)
    return rid


def plain(title):
    def work(side):
        alice = side.people[0]
        rid, _ = submit(alice, title, "none")
        wait(alice, rid, ENDED)
        return rid

    return work


def undeclared(side):
    """An operation of the state that the contract does not have."""
    alice = side.people[0]
    rid, _ = submit(alice, "undeclared", "none")
    result = wait(alice, rid, ["blocked", *ENDED])
    assert result["status"] == "failed" and result["error"]["code"] == "undeclared_operation", result
    assert result["error"]["responsible"] == "package_author", result
    assert result["error"]["retryable"] is False, result
    return rid


WORK = {
    "complete": complete,
    "refused": decided,
    "person": cancelled("ask card", "waiting_interaction"),
    "computing": cancelled("slow 8000", "running"),
    "dispatched": dispatched,
    "recovered": recovered,
    "undeclared": undeclared,
    "one_of_three_fails": plain("several"),
    "needed_child_fails": plain("alone"),
    "refused_after_child": plain("late"),
    "failed_child_adopted": plain("naive"),
    "workbook": plain("table"),
}


def handoff(mode, end):
    """The package of runtime_execution.py, whose effects are declared: a reviewer or nobody."""

    def work(side):
        alice, editor, _ = side.people
        rid, _ = submit(alice, "file-parity" if end == "file" else "handoff", mode)
        if mode == "interactive":
            wait(alice, rid, ["waiting_interaction"])
            answer(editor, rid) if end == "confirm" else states.take_back(alice, rid)
        wait(alice, rid, ENDED)
        return rid

    return work


def denied(side):
    """An effect that the contract does not declare stops the request. A person ends it."""
    alice = side.people[0]
    rid, _ = submit(alice, "unregistered")
    wait(alice, rid, ["blocked"])
    states.take_back(alice, rid)
    wait(alice, rid, ENDED)
    return rid


WORK.update(
    confirmed=handoff("interactive", "confirm"),
    withdrawn=handoff("interactive", "cancel"),
    silent=handoff("none", None),
    file=handoff("none", "file"),
    denied=denied,
)


def text(name, data):
    """The cells of a workbook, with their types, or the text of any other file."""
    if not name.endswith(".xlsx"):
        return data.decode()
    return {sheet.title: [list(row) for row in sheet.iter_rows(values_only=True)] for sheet in load_workbook(BytesIO(data))}


def outcome(side, rid):
    """What the caller gets, with the files as text."""
    client = side.people[0]
    seen = client.rpc("get", request_id=rid)
    files = {}
    for item in seen["files"]:
        if item["kind"] == "final":
            about = {"file_id": item["file_id"], "revision": item["revision"]}
            with client.stream("file", request_id=rid, **about) as response:
                files[item["name"]] = text(item["name"], response.read())
    return {
        "status": seen["status"],
        "phase": (seen.get("progress") or {}).get("phase"),
        "result": seen.get("result"),
        "error": (seen.get("error") or {}).get("code"),
        "files": files,
    }


def observed(side, calls, names):
    """Runs the cases on one host. Writes are counted in its database, `calls` by the called
    program itself; without one that case does not claim a count."""
    found, met, raw = {}, set(), {}
    for name in names:
        before = side.writes(), calls and calls()
        rid = WORK[name](side)
        trace, raw[name] = side.trace(rid)
        side.file(name, rid)
        counts = {"writes": side.writes() - before[0]}
        if calls:
            counts["calls"] = calls() - before[1]
        if name == "dispatched":
            counts["postings"] = side.postings(side.order)
        found[name] = {
            "trace": trace.lines,
            "child": trace.children,
            "looks": "looks" in trace.met,
            **outcome(side, rid),
            **counts,
        }
        met |= trace.met
    return found, met, raw


def expected(name):
    """One contract for both hosts."""
    row = TABLE["cases"][name]
    fields = ("trace", "child", "status", "phase", "result", "error", "files", "writes", "calls", "postings")
    return {key: row[key] for key in fields if key in row}


def differences(found, host):
    """Every field in which a host is not what the table says."""
    wrong = []
    for name, seen in found.items():
        for key, wanted in expected(name).items():
            if seen.get(key) != wanted:
                wrong.append({"case": name, "host": host, "field": key, "expected": wanted,
                              "found": seen.get(key)})
    return wrong


@contextlib.contextmanager
def development(pool):
    """A development Host with the package, its private service in a project of its own."""
    before = os.environ.get("DEVDESK_SDK")
    os.environ["DEVDESK_SDK"] = str(pool.sdk)
    root = pool.root / "dev"
    host, origin = start(pool.host, root, None, pool.out)
    try:
        admin = Client(origin, timeout=90)
        service = pool.cfg["service"]
        target = activate(admin, Path(pool.cfg["packages"][pool.cfg["digest"]]), service)
        if CHILD in pool.cfg.get("internal_services", {}):
            bind(admin, target)
        people = grants(admin, {service: target})
        yield Development(
            admin, target, root, *[people[name][service] for name in ("alice", "editor", "bob")]
        )
    finally:
        stop(host)
        if before is None:
            del os.environ["DEVDESK_SDK"]
        else:
            os.environ["DEVDESK_SDK"] = before


def bind(admin, target):
    domain = target["service"].rsplit(".", 1)[0]
    project = admin.call(
        "domain.project.create",
        epoch=admin.call("query.domain.active", domain_id=domain)["epoch"],
        domain_id=domain,
        title="checks",
        command_id=str(uuid.uuid4()),
    )["id"]
    child = {"target_project_id": project, "target_service": CHILD, "target_version": 1}
    admin.call("service.bind", **target, **child, enabled=True)


def cluster(pool, deploy=states.deploy):
    """Control and Runtime with the same package, signed."""
    second = uuid.uuid4().hex + uuid.uuid4().hex
    pool.cfg["tokens"][second] = {"role": "requester", "principal": "bob"}
    deploy(pool)
    pool.start("runtime")
    tokens = (pool.tokens["requester"], pool.tokens["reviewer"], second)
    return Cluster(pool, *[External(pool.url, pool.scope, token) for token in tokens])


def both(pool, names):
    """The cases on either host, and the records they come from."""
    found, met, raw = {}, set(), {}
    with development(pool) as side:
        found[side.name], seen, raw[side.name] = observed(side, pool.calls, names)
        met |= seen
    side = cluster(pool)
    found[side.name], seen, raw[side.name] = observed(side, pool.calls, names)
    return found, met | seen, raw


def keep(pool, name, value):
    (pool.out / f"{name}.json").write_text(json.dumps(value, indent=1, ensure_ascii=False))


def accounted(met, group):
    """What the comparison left out is listed with a reason, and nothing is listed in vain."""
    listed = {name for name, row in TABLE["left_out"].items() if group in row["met_by"]}
    assert met == listed, {"not listed": met - listed, "never met": listed - met}


def parity(pool):
    """The same comparison for a strict package on hosts that runtime_execution.py prepared."""
    found, raw = {}, {}
    with development(pool) as side:
        found[side.name], met, raw[side.name] = observed(side, None, STRICT)
    side = cluster(pool, lambda pool: pool.start("control"))
    found[side.name], seen, raw[side.name] = observed(side, None, STRICT)
    keep(pool, "parity", {"found": found, "records": raw})
    wrong = judge(found)
    assert not wrong, told(wrong)
    accounted(met | seen, "strict")


@contextlib.contextmanager
def deployed(args):
    child = {CHILD: {"version": 1, "relay": []}}
    with scene(args, change=package, lease_ms=15000, internal_services=child) as pool:
        # The development Host starts the processor under another name.
        (pool.sdk / "lib/materials/run_v4.py").write_text(PROCESSOR)
        yield pool


def judge(found):
    return [wrong for host, cases in found.items() for wrong in differences(cases, host)]


def told(wrong):
    return json.dumps(wrong, indent=1, ensure_ascii=False)


def same(args):
    """Every case on both hosts is what the table says, and nothing else is left out."""
    with deployed(args) as pool:
        found, met, raw = both(pool, SAME)
        keep(pool, "found", found)
        keep(pool, "records", raw)
        wrong = judge(found)
        assert not wrong, told(wrong)
        accounted(met, "same")
    replays.again(args, SAME)


def planted(args):
    """A wrong rule in the kernel that both hosts share. They agree with each other, and the table
    names the case and the field. The Host has to be built with the feature `planted-rules`."""
    honest = args.host
    for rule, row in TABLE["planted"].items():
        name = row["case"]
        with deployed(args) as pool:
            wrapper = pool.root / "planted-host"
            wrapper.write_text(
                f"#!/bin/sh\nexport DEVDESK_PLANTED_RULE={rule}\nexec "
                + shlex.quote(str(honest.resolve()))
                + ' "$@"\n'
            )
            wrapper.chmod(0o700)
            pool.host = wrapper
            found, _, _ = both(pool, [name])
            wrong = judge(found)
            keep(pool, f"planted-{rule}", {"found": found, "wrong": wrong})
        fields = {"development": set(), "cluster": set()}
        for item in wrong:
            fields[item["host"]].add(item["field"])
        assert fields["development"] == fields["cluster"] == set(row["found_by"]), told(wrong)
        local, remote = (found[host][name] for host in ("development", "cluster"))
        for key in expected(name):
            assert local[key] == remote[key], (key, local, remote)
        print(f"planted {rule}: both hosts agree, the table finds {sorted(row['found_by'])}")


def tool(args):
    """A write of an agent that a person approves. Development has no agents of this kind, so the
    cluster is compared with the table alone."""
    with tools.deployment(args) as pool:
        tools.provisioned(pool)
        before = tools.balances(pool)
        work = tools.Round(pool, "tool")
        assert work.issue("stock.bolt", 2)["status"] == "awaiting_approval"
        assert tools.balances(pool) == before
        work.approve()
        assert work.issue("stock.bolt", 2)["status"] == "committed"
        work.deliver("two bolts")
        after = tools.balances(pool)
        moved = {key: after[key] - before[key] for key in after if after[key] != before[key]}
        alone(pool, "tool", work.id, moved=moved)
    replays.again(args, ["tool"])


def order(args):
    """A payment that was carried out goes back when the order is cancelled before its delivery.
    Only a cluster dispatches a Saga."""
    settings = {"change": sagas.package, "declared": sagas.declared()}
    with saga.deployment(args, **settings) as pool:
        pool.reset()
        made = sagas.ready_to_ship(pool)
        sagas.cancel(made)
        made.approve("refund")
        made.wait()
        moved = {
            target: saga.db(
                pool, target, "SELECT action,units FROM postings WHERE subject=? ORDER BY rowid",
                made.order,
            )
            for target in ("bank", "sales", "stock")
        }
        sent = "SELECT action,count(*) FROM arrival WHERE op='execute' GROUP BY action"
        calls = {target: dict(saga.db(pool, target, sent)) for target in moved}
        moved = {target: [list(row) for row in rows] for target, rows in moved.items()}
        alone(pool, "order", made.actor.id, moved=moved, calls=calls)
    replays.again(args, ["order"])


def alone(pool, name, rid, **counted):
    """One case of a cluster against the table, and its history once more offline."""
    rows = replays.history(pool, rid)
    seen = pool.rpc("get", request_id=rid)
    found = {
        "trace": traces.timeline(rows),
        "status": seen["status"],
        "result": seen.get("result"),
        "error": (seen.get("error") or {}).get("code"),
        **counted,
    }
    keep(pool, name, found)
    row = TABLE["cluster_only"][name]
    wrong = {key: found[key] for key in found if found[key] != row[key]}
    assert not wrong, told(wrong)
    replays.file(pool, name, rid)


def reliability(args):
    """A real development Host, with the SDK started afresh after every event."""
    with deployed(args) as pool, development(pool) as side:
        admin, target = side.orders.admin, side.orders.target
        alice, editor, _ = side.people
        file = alice.upload("meter.png", picture(), str(uuid.uuid4()))["file_id"]
        rid, params = submit(alice, "full meter", files=[file])
        wait(alice, rid, ["waiting_interaction"])
        from urllib.parse import urlencode

        # Persist just the first delivery, then lose the consumer before the decision.
        with alice.fetch("/service/feed?" + urlencode(target),
                         headers={"X-DevDesk-Feed-Version": "2"}) as stream:
            page = json.load(stream)
        assert len(page["items"]) > 1
        assert page["items"][0]["request_id"] == rid and page["items"][0]["seq"] == 1
        position = page["item_cursors"][0]
        later, _ = submit(alice, "decide")
        wait(alice, later, ["waiting_interaction"])
        newest = alice.rpc("list_requests", limit=1)
        assert newest["items"][0]["request_id"] == later
        waiting = alice.rpc("list_requests", limit=1, cursor=newest["next_cursor"])
        assert waiting["items"][0]["request_id"] == rid
        assert waiting["items"][0]["status"] == "waiting_interaction"
        answer(editor, later, "reject")
        wait(alice, later, ENDED)
        hook = admin.call(
            "service.webhook_create", **target, source="site",
            url="https://hooks.example.invalid/rehearsal", events=["request.completed"],
        )
        admin.call("service.webhook_revoke", **target, webhook_id=hook["webhook_id"])
        answer(editor, rid)
        final = wait(alice, rid, ENDED)
        assert final["status"] == "completed", final["status"]
        probe = r"""
import {createServiceClient} from "./sdk/service-client/index.mjs";
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
const {baseUrl,token,scope,id,position}=JSON.parse(readFileSync(0,"utf8"));
const c=createServiceClient({baseUrl,token,scope});
const signal=AbortSignal.timeout(15000);
const snap=await c.call("get",{request_id:id},{signal});
const url=new URL("/service/feed",baseUrl);
url.search=new URLSearchParams({...scope,cursor:0,wait:0});
const legacy=await (await fetch(url,{headers:{authorization:"Bearer "+token}})).json();
assert.ok(legacy.items.length>1 && !("item_cursors" in legacy));
const received=[1];
let cursor=position;
while(received.length<snap.revision) {
  const it=c.feed({cursor,signal,waitSeconds:1});
  const {value}=await it.next();
  await it.return();
  assert.ok(value.cursor>cursor);
  cursor=value.cursor;
  if(value.event.request_id===id) received.push(value.event.seq);
}
assert.deepEqual(received,Array.from({length:snap.revision},(_,i)=>i+1));
for(let n=0;n<66;n++)
  assert.equal((await c.events(id,{cursor:snap.revision,signal}).next()).done,true);
console.log("feed restart, terminal streams:",received.length,66);
"""
        subprocess.run(
            ["node", "--input-type=module", "-e", probe], cwd=ROOT, check=True,
            input=json.dumps({"baseUrl": alice.origin, "token": alice.token,
                              "scope": target, "id": rid, "position": position}), text=True, timeout=40,
        )
        domain = target["service"].rsplit(".", 1)[0]
        epoch = admin.call("query.domain.active", domain_id=domain)["epoch"]
        admin.call("service.history.purge", **target, domain_id=domain, domain_epoch=epoch,
                   request_id=rid, expected_revision=final["revision"])
        for title in ("full meter", "other"):
            try:
                alice.rpc("submit", **dict(params, input={"title": title}))
            except ValueError as exc:
                assert "idempotency_conflict" in str(exc), exc
            else:
                raise AssertionError("a purged submission was accepted again")
        second, _ = submit(alice, "decide")
        assert second != rid
        wait(alice, second, ["waiting_interaction"])
        answer(editor, second, "reject")
        wait(alice, second, ENDED)


def ocr(args):
    """No inspection package or external model: eight metered crops via loopback TLS."""
    from runtime_ocr_gateway import gateway
    from runtime_scenes import customize

    def metered(directory, manifest):
        customize(directory, manifest)
        with (directory / "runtime/worker.mjs").open("a") as worker:
            worker.write("""
handlers["intake-register.register"] = ({files, state}) =>
  !state ? {state:{stage:"ask"},effect:{kind:"material",operation:"recognize",
    materials:files.map(f=>f.file_id),
    regions:Array.from({length:8},(_,i)=>({key:"r"+i,rect:[0,0,1,1]}))}}
  : {state:{stage:"wait"},effect:{kind:"interaction",role:"reviewer",schema:{type:"object"},actions:["confirm"]}};
""")

    with scene(args, change=metered) as pool:
        pool.sdk = ROOT / "sdk/domain"
        result = gateway(pool, neutral=True)
        assert result["statuses"] == TABLE["external_cases"]["unsettled_cost"]["status"]


CASES = {"ocr": ocr, "reliability": reliability, "same": same, "tool": tool, "order": order, "planted": planted}

if __name__ == "__main__":
    main(__doc__, CASES)
