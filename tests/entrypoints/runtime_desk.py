"""An approver and an operator do their work on the cluster page, and nowhere else.

`lists` compares the three reading calls with the database and the target's own ledger. The other
cases drive the built page in Chromium with runtime_desk.mjs. What it did is then judged by the
ledger in the database and by the bank's own postings, never by what the page said.
"""

import json
import secrets
import subprocess
import time
from pathlib import Path

from domain_runtime import ROOT, until
from runtime_pool import post, stop
from runtime_saga import Order, adapter, db, fault, pool_sql
from runtime_saga_scenes import cancel, entry, main, paid, refunds, resolve


def desk(pool, call, role, token=None, **params):
    body = {"method": "service." + call, "params": dict(pool.scope, **params)}
    return post(pool.url, token or pool.tokens[role], "/rpc", body)["result"]


def refused(code, call):
    try:
        call()
    except AssertionError as error:
        assert code in str(error), error
        return
    raise AssertionError(f"{code} expected")


def approvals(pool, **params):
    return desk(pool, "approvals", "approver", **params)["items"]


def review(order):
    return desk(order.pool, "review", "admin", request_id=order.actor.id)


def offered(order, action):
    """The action an administrator is offered, with what it asks for."""
    found = [i for i in review(order)["actions"] if i["action"] == action]
    assert len(found) <= 1, found
    return found and found[0]


def lists(pool):
    first, order = Order(pool), paid(pool)
    order.wait()
    waiting = until(lambda: len(found := approvals(pool)) == 2 and found)
    # The oldest question comes first, and each one names its request.
    assert [i["request_id"] for i in waiting] == [first.actor.id, order.actor.id]
    pages = desk(pool, "approvals", "approver", limit=1)
    assert [i["key"] for i in pages["items"]] == [waiting[0]["key"]]
    pages = desk(pool, "approvals", "approver", limit=1, cursor=pages["next_cursor"])
    assert [i["key"] for i in pages["items"]] == [waiting[1]["key"]]
    item = waiting[1]
    assert (item["units"], item["currency"], item["action"]) == (4000, "CNY", "refund")
    assert item["direction"] == "reverse" and item["asked_by"] == "requester"
    assert item["target"]["account"] and item["target"]["name"] == "bank", item
    assert item["original"]["receipt"] == entry(order)
    assert (item["original"]["units"], item["original"]["returned"]) == (10000, 0)
    assert item["decisions"] == ["approve", "reject"] and not item["blocked"]
    assert item["payload"]["order"] == order.order
    # Others see nothing of it, also an approver who placed the order himself.
    for role in ("requester", "reviewer", "admin"):
        assert desk(pool, "approvals", role)["items"] == []
    refused("denied", lambda: desk(pool, "requests", "approver"))
    refused(
        "denied", lambda: desk(pool, "review", "reviewer", request_id=first.actor.id)
    )
    search(pool, first, order)

    step = order.wait()
    reject = {"key": step["key"], "digest": step["digest"], "attempt": step["attempt"]}
    order.actor.command("approver", "reject", reason="wrong amount", **reject)
    until(lambda: order.wait()["op"] == "review")
    charge = order.approvals["charge"][0]
    replace = offered(order, "replace_undo")
    assert replace["key"] == charge and replace["inputs"][0]["max"] == 10000, replace
    accept = offered(order, "accept_residual")
    assert accept["inputs"][0]["exact"] == 10000, accept
    assert not offered(order, "cancel") and not offered(order, "resume")
    [bill] = [i for i in review(order)["operations"] if i["key"] == charge]
    assert bill["residual"] == 10000 and bill["audit"]["evidence"], bill
    resolve(order, "replace_undo", key=charge, units=10000)
    [item] = [i for i in approvals(pool) if i["request_id"] == order.actor.id]
    [before] = item["replaces"]
    assert (before["ended"], before["reason"]) == (
        "refused_by_approver",
        "wrong amount",
    )
    order.approve("refund")
    order.approve("release")
    order.result("cancelled")
    assert refunds(order) == [(10000, entry(order))]
    cancel(first)
    first.wait()
    until(lambda: approvals(pool) == [])
    return {"item": item}


def asked_again(pool):
    """An approval was taken back. The same content is asked for again, and a page that still
    shows the first question cannot answer the second one."""
    order = paid(pool)
    order.wait()
    # Nothing leaves in the meantime, so the approval can be taken back.
    for process in pool.adapters:
        stop(process)

    def approve(item):
        fields = {key: item[key] for key in ("key", "digest", "revision")}
        until_ = item["valid_until"]
        return order.actor.command("approver", "approve", until=until_, **fields)

    [first] = approvals(pool)
    approve(first)
    assert approvals(pool) == []
    order.actor.command(
        "approver",
        "revoke",
        key=first["key"],
        digest=first["digest"],
        until=first["valid_until"],
    )
    [second] = approvals(pool)
    assert second["digest"] == first["digest"] and second["payload"] == first["payload"]
    assert second["version"] != first["version"]
    refused("revision_conflict", lambda: approve(first))
    assert approvals(pool) == [second]
    approve(second)
    pool.adapters = [adapter(pool), adapter(pool)]
    until(lambda: refunds(order) == [(4000, entry(order))])
    # A caller that names no revision goes on as before.
    order.approve("refund")
    order.approve("release")
    order.result("cancelled")
    return {"revisions": [first["revision"], second["revision"]]}


def split(pool):
    """The ledger may also be stored in parts. Both layouts show the same."""
    waiting, refusing = Order(pool), paid(pool)
    waiting.wait()
    step = refusing.wait()
    reject = {"key": step["key"], "digest": step["digest"], "attempt": step["attempt"]}
    refusing.actor.command("approver", "reject", reason="wrong amount", **reject)
    until(lambda: refusing.wait()["op"] == "review")

    def shown():
        view = review(refusing)
        return approvals(pool), view["operations"], view["actions"], view["request"]

    before = shown()
    assert before[0] and before[1] and before[2]
    for process in pool.peers + pool.adapters:
        stop(process)
    copy = ["docker", "cp", str(ROOT / "sql/runtime"), f"{pool.database}:/tmp/runtime"]
    subprocess.run(copy, check=True, capture_output=True)
    for script in ("backfill", "activate"):
        pool_sql(
            pool, f"\\set scope '{scope(waiting)}'\n\\i /tmp/runtime/{script}.sql\n"
        )
    pool.fresh = False
    pool.peers = [pool.start("control"), pool.start("runtime")]
    waiting.actor.url = refusing.actor.url = pool.url
    assert shown() == before
    charge = refusing.approvals["charge"][0]
    resolve(refusing, "replace_undo", key=charge, units=10000)
    refusing.approve("refund")
    # The platform is at work: nobody is asked what becomes of the money.
    assert not offered(refusing, "accept_residual"), review(refusing)["actions"]
    pool.adapters = [adapter(pool), adapter(pool)]
    refusing.approve("release")
    refusing.result("cancelled")
    cancel(waiting)
    waiting.wait()
    return {"operations": len(before[1])}


def search(pool, first, order):
    def ids(role="admin", **params):
        return [
            i["request_id"] for i in desk(pool, "requests", role, **params)["items"]
        ]

    a, b = first.actor.id, order.actor.id
    assert ids() == [b, a], "the latest first"
    assert ids(request_id=a) == [a] and ids(request_key=first.request_key) == [a]
    assert ids(request_key="nobody") == []
    assert ids(responsible="approver") == [b, a] and ids(responsible="operator") == []
    assert ids(status=["cancelling"]) == [b]
    accepted = int(
        pool_sql(
            pool,
            "SELECT body->>'created_at' FROM runtime_record "
            f"WHERE kind='request' AND key='{b}'",
        )
    )
    assert ids(since=accepted) == [b] and ids(until=accepted) == [a]
    page = desk(pool, "requests", "admin", limit=1)
    assert ids(limit=1, cursor=page["next_cursor"]) == [a]
    assert ids("requester") == [b, a] and ids("requester", owner="else") == [b, a]
    line = desk(pool, "requests", "requester", request_id=a)["items"][0]
    assert "node" not in line and line["responsible"] == "approver", line
    refused("invalid_responsible", lambda: ids(responsible="nobody"))
    refused("invalid_cursor", lambda: ids(cursor="x"))


def browse(pool, scene, *orders, **more):
    """Runs one scene of the page. It gets the logins over stdin, never in an argument."""
    return run_page(
        pool, scene, [order.actor.id for order in orders], {**pool.tokens, **more}
    )


def run_page(pool, scene, requests, tokens, **details):
    given = {
        **details,
        "scene": scene,
        "url": pool.url,
        "scope": pool.scope,
        "tokens": tokens,
        "requests": requests,
        "out": str(pool.out),
    }
    done = subprocess.run(
        ["node", "--input-type=module", "-e", SCENES.read_text()],
        cwd=ROOT / "web",
        input=json.dumps(given),
        text=True,
        capture_output=True,
        check=False,
        timeout=150,
    )
    (pool.out / f"page-{scene}.log").write_text(done.stdout + done.stderr)
    assert done.returncode == 0, done.stderr[-3000:]
    return json.loads(done.stdout)


SCENES = Path(__file__).with_suffix(".mjs")


def ledger(order):
    """The operations of the order as the database holds them."""
    operations = json.loads(
        pool_sql(
            order.pool,
            "SELECT runtime_snapshot(scope)->'operations' FROM runtime_layout "
            f"WHERE scope='{scope(order)}' AND phase='active' UNION ALL "
            "SELECT body->'operations' FROM runtime_record WHERE kind='meta' "
            f"AND key='transactions' AND scope='{scope(order)}' AND body ? 'operations'",
        )
    )
    return [op for op in operations.values() if op["owner"] == order.actor.id]


def scope(order):
    return pool_sql(
        order.pool,
        "SELECT scope FROM runtime_record WHERE kind='request' "
        f"AND key='{order.actor.id}'",
    )


def notes(order, kind):
    """(who, units) for every decision of this kind in the order's ledger."""
    return sorted(
        (note["actor"], op["spec"]["units"])
        for op in ledger(order)
        for note in op["review"]["history"]
        if note["kind"] == kind
    )


def paged(case):
    """The Controls of this case serve the built page."""

    def run(pool):
        built = ROOT / "web/dist/core"
        assert (built / "cluster.html").exists(), "npm --prefix web run build:core"
        pool.cfg["web_root"] = str(built)
        pool.reset()
        return case(pool)

    return run


def vacant(pool):
    """The target sells one item at a time. The next order waits until the hold has run out."""
    held = "select count(*) from holds where state='held' and until_ms>?"
    until(lambda: db(pool, "stock", held, int(time.time() * 1000)) == [(0,)])


def finish(order, *actions):
    for action in actions:
        order.approve(action)


@paged
def approver(pool):
    """Every decision of a refund is made on the page, which never has to be loaded again."""
    order = paid(pool)
    order.wait()
    seen = browse(pool, "approver", order)
    order.wait()
    assert refunds(order) == [(4000, entry(order)), (6000, entry(order))]
    decided = [i for i in notes(order, "approved") if i[1] in (4000, 6000)]
    assert decided == [("approver", 4000), ("approver", 6000)], decided
    order.result("cancelled")
    return seen


@paged
def operator(pool):
    """The bank declines a refund. An administrator plans another one and signs for the rest."""
    order = paid(pool)
    order.wait()
    fault(pool, "refund", reject=True, once=True)
    order.approve("refund")
    until(lambda: order.wait()["op"] == "review")
    seen = browse(pool, "operator", order)
    end = order.wait()
    view = order.snapshot()
    assert end["op"] == "failed", view
    assert view["error"]["code"] == "closed_with_residual", view
    [left] = view["settlement"]["items"]
    assert (left["units"], left["responsible"]) == (6000, "财务 王"), left
    assert refunds(order) == [(4000, entry(order))]
    resolutions = review(order)["request"]["resolutions"]
    assert [(i["action"], i["by"]) for i in resolutions] == [
        ("replace_undo", "admin"),
        ("accept_residual", "admin"),
    ], resolutions
    return seen


@paged
def decisions(pool):
    """A refusal, content that changes under the dialog, a person without the right, and a right
    that is withdrawn while the page is open."""
    deputy, owner = secrets.token_hex(24), secrets.token_hex(24)
    more = {
        deputy: {"principal": "deputy", "role": "approver"},
        owner: {"principal": "requester", "role": "approver"},
    }
    # An order takes the last login of a role, which has to stay the ordinary approver.
    pool.cfg["tokens"] = more | pool.cfg["tokens"]
    pool.reset()
    orders = [paid(pool)]
    vacant(pool)
    orders.append(paid(pool))
    for order in orders:
        order.wait()
    # Nothing leaves while the page is watched, so an approval can still be taken back.
    for process in pool.adapters:
        stop(process)
    seen = browse(pool, "decisions", *orders, deputy=deputy, owner=owner)
    rejected, changed = orders
    refusal = [op["rejection"] for op in ledger(rejected) if op.get("rejection")]
    assert [(i["principal"], i["reason"]) for i in refusal] == [
        ("approver", "金额与申请不符")
    ], refusal
    asked = [i for i in notes(changed, "approved") if i[1] == 4000]
    assert asked == [("approver", 4000), ("deputy", 4000)], asked
    assert refunds(rejected) == refunds(changed) == []
    # The first approver has lost the right, so the page's approval is void as well.
    token = secrets.token_hex(24)
    pool.cfg["tokens"][token] = {"principal": "second", "role": "approver"}
    pool.fresh = False
    pool.start("control")
    pool.adapters = [adapter(pool), adapter(pool)]
    for order in orders:
        order.actor.url = pool.url
        order.actor.tokens["approver"] = token
    until(lambda: rejected.wait()["op"] == "review")
    charge = rejected.approvals["charge"][0]
    resolve(rejected, "replace_undo", key=charge, units=10000)
    finish(rejected, "refund", "release")
    until(lambda: (changed.snapshot()["saga_next"] or {}).get("op") == "approve")
    finish(changed, "refund", "refund", "release")
    for order in orders:
        order.result("cancelled")
    assert refunds(changed) == [(4000, entry(changed)), (6000, entry(changed))]
    return seen


@paged
def dropped(pool):
    """The answer to an approval gets lost, then two tabs approve the same refund."""
    order = paid(pool)
    order.wait()
    seen = browse(pool, "dropped", order)
    until(lambda: len(refunds(order)) == 2)
    decided = [i for i in notes(order, "approved") if i[1] in (4000, 6000)]
    assert decided == [("approver", 4000), ("approver", 6000)], decided
    order.approve("release")
    order.result("cancelled")
    assert refunds(order) == [(4000, entry(order)), (6000, entry(order))]
    return seen


@paged
def pagination(pool):
    order = paid(pool)
    order.wait()
    seen = browse(pool, "pagination", order)
    seen["actual"] = browse(pool, "approver", order)
    order.wait()
    assert refunds(order) == [(4000, entry(order)), (6000, entry(order))]
    order.result("cancelled")
    return seen


CASES = {
    "pagination": pagination,
    "lists": lists,
    "asked_again": asked_again,
    "split": split,
    "approver": approver,
    "operator": operator,
    "decisions": decisions,
    "dropped": dropped,
}

if __name__ == "__main__":
    main(__doc__, "desk", CASES)
