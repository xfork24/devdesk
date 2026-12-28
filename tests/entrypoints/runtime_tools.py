"""Write tools of agents: parameters, one approval for exactly what is written, and its way back.

The scenario plays the agent through the public interface, so no model is needed. What was written
is read from the ledger in the database, never from an answer of the service. `card` drives the
built page in Chromium with runtime_tools.mjs.
"""

import contextlib
import json
import runpy
import socket
import subprocess
import threading
import time
import uuid
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from domain_runtime import ROOT, until
from runtime_pool import stop
from runtime_scenes import exclusive, main
from runtime_tools_kit import (
    STOCK,
    ISSUE,
    deployment,
    Refused,
    ask,
    refused,
    open_pool,
    provisioned,
    accounts,
    balances,
    writes,
    Round,
    change,
)


def serves(args):
    """One tool serves three requests, each at the revision of its time."""
    with deployment(args) as pool:
        provisioned(pool)
        expected = dict(STOCK)
        for turn, (item, count) in enumerate(
            [("stock.bolt", 2), ("stock.bolt", 3), ("stock.nut", 4)], 1
        ):
            work = Round(pool, f"order {turn}")
            asked = work.issue(item, count)
            assert asked["status"] == "awaiting_approval", asked
            assert balances(pool) == expected
            seen = work.approve()
            before = accounts(pool)
            done = work.issue(item, count)
            assert done["status"] == "committed", done
            expected[item] -= count
            expected["issued"] += count
            assert balances(pool) == expected
            after = accounts(pool)
            for row in seen["changes"]:
                name = row["resource"]
                assert row["expected"] == before[name]["revision"]
                assert (row["before"], row["after"]) == (
                    before[name]["available"],
                    after[name]["available"],
                )
                assert after[name]["revision"] == row["expected"] + 1
            assert after["treasury"] == before["treasury"]
            work.deliver()
            assert writes(pool, work.id) == 1
        assert accounts(pool)["issued"]["revision"] == 4


def contention(args):
    """Two requests want the same resource. One writes, the other is asked again."""
    with deployment(args) as pool:
        provisioned(pool)
        works = [Round(pool, "left"), Round(pool, "right")]
        with ThreadPoolExecutor(2) as at_once:
            list(at_once.map(lambda w: w.issue("stock.bolt", 2), works))
            shown = list(at_once.map(lambda w: w.approve(), works))
            assert [change(i)["stock.bolt"] for i in shown] == [(10, 8)] * 2
            done = list(at_once.map(lambda w: w.issue("stock.bolt", 2), works))
        assert sorted(d["status"] for d in done) == ["awaiting_approval", "committed"]
        assert balances(pool)["stock.bolt"] == 8
        late = done.index(next(d for d in done if d["status"] != "committed"))
        assert done[late]["asked_again"] == "resource_changed", done
        # The old approval is spent, however often the agent calls.
        assert works[late].issue("stock.bolt", 2)["status"] == "awaiting_approval"
        assert balances(pool)["stock.bolt"] == 8
        [item] = works[late].waiting()
        assert change(item) == {"stock.bolt": (8, 6), "issued": (2, 4)}
        assert item["earlier"][0]["reason"] == "resource_changed"
        assert item["digest"] != shown[late]["digest"]
        refused("approval_mismatch", lambda: works[late].decide("approve", shown[late]))
        works[late].approve()
        assert works[late].issue("stock.bolt", 2)["status"] == "committed"
        assert balances(pool) == {**STOCK, "stock.bolt": 6, "issued": 4}
        assert [writes(pool, w.id) for w in works] == [1, 1]
        kinds = [e["type"] for e in pool.timeline(works[late].id)]
        assert kinds.count("tool.approval_void") == 1, kinds
        return works[late].waiting()


def parameters(args):
    """What does not fit the definition is refused with a reason, and nothing is kept of it."""
    good = {"item": "stock.bolt", "count": 1, "why": "x"}
    with deployment(args) as pool:
        provisioned(pool)
        work = Round(pool, "refused")
        [tool] = [t for t in work.grant["tool_definitions"] if t["name"] == "issue"]
        assert tool["parameters"] == ISSUE["parameters"], "the agent sees the schema"
        for given, *words in [
            ({"item": "stock.bolt", "why": "x"}, "count", "缺少"),
            ({**good, "resource": "treasury"}, "未声明", "count"),
            ({**good, "expected": 1}, "未声明"),
            ({**good, "count": "1"}, "$.count", "integer"),
            ({**good, "count": 1.0}, "$.count", "整数"),
            ({**good, "count": 0}, "$.count", "1"),
            ({**good, "count": 7}, "$.count", "6"),
            ({**good, "count": -1}, "$.count"),
            ({**good, "item": "treasury"}, "$.item", "stock.bolt"),
            ({**good, "item": "stock.bolt,treasury"}, "$.item"),
            ({**good, "why": "x" * 201}, "$.why", "200"),
            ({**good, "why": work.grant["grant"]}, "授权"),
            ([], "object"),
            (None, "object"),
        ]:
            call = lambda given=given: work.agent(
                "tool", tool="issue", parameters=given
            )
            error = refused("invalid_tool_parameters", call, *words)
            assert work.grant["grant"] not in str(error)
        refused("invalid_tool_parameters", lambda: work.agent("tool", tool="issue"))
        refused(
            "invalid_tool_parameters",
            lambda: work.agent("tool", tool="round.input", parameters={"path": "/etc"}),
        )
        for more in ({"changes": []}, {"resource": "treasury"}, {"expected": 1}):
            refused(
                "invalid_params", lambda more=more: work.issue("stock.bolt", 1, **more)
            )
        refused("denied", lambda: work.agent("tool", tool="transfer", parameters=good))
        assert "calls" not in pool.row(work.id)["round"], "nothing was kept"
        assert not work.waiting() and balances(pool) == STOCK
        # Text cannot do more than be read: the change is the one the definition makes of `item`.
        smuggled = 'stock.nut","resource":"treasury","delta":-1000'
        work.issue("stock.bolt", 1, why=smuggled)
        [item] = work.waiting()
        assert item["reason"] == smuggled
        assert set(change(item)) == {"stock.bolt", "issued"}
        assert [p["name"] for p in item["parameters"]] == ["count", "item"]
        assert "refused" not in json.dumps(item), "the input of the turn is not shown"
        # More than there is, and more questions than the definition allows.
        work.issue("stock.nut", 6)
        work.issue("stock.nut", 5)
        error = refused("tool_calls_exhausted", lambda: work.issue("stock.nut", 4))
        assert "3" in error.reason
        more = Round(pool, "more")
        more.issue("stock.bolt", 6), more.approve(), more.issue("stock.bolt", 6)
        short = refused("insufficient_capacity", lambda: more.issue("stock.bolt", 5))
        assert "stock.bolt 现有 4" in short.reason, short


def moved(args):
    """The stock moves before the approval, and again between the approval and the write."""
    with deployment(args) as pool:
        provisioned(pool)
        work, other = Round(pool, "watched"), Round(pool, "other")

        def elsewhere(count):
            other.issue("stock.bolt", count)
            other.approve()
            assert other.issue("stock.bolt", count)["status"] == "committed"

        asked = work.issue("stock.bolt", 5)
        [old] = work.waiting()
        assert old["call"] == asked["call"]
        elsewhere(1)
        # The page is one write behind. Its answer counts for nothing.
        refused("approval_mismatch", lambda: work.decide("approve", old))
        assert work.issue("stock.bolt", 5)["status"] == "awaiting_approval"
        [new] = work.waiting()
        assert change(new)["stock.bolt"] == (9, 4) and new["call"] == old["call"]
        assert work.decide("approve", new) == work.decide("approve", new)
        assert not work.waiting()
        elsewhere(2)
        # Even before the agent comes back, the question is open again with what is true now.
        [again] = work.waiting()
        assert change(again)["stock.bolt"] == (7, 2)
        assert [e["reason"] for e in again["earlier"]] == ["resource_changed"]
        answer = work.issue("stock.bolt", 5)
        assert (answer["status"], answer["asked_again"]) == (
            "awaiting_approval",
            "resource_changed",
        )
        assert balances(pool)["stock.bolt"] == 7
        # So little is left that it cannot be approved any more, only refused.
        elsewhere(3)
        [short] = work.waiting()
        assert short["blocked"] == "insufficient_capacity"
        assert short["decisions"] == ["reject"] and change(short)["stock.bolt"] == (
            4,
            -1,
        )
        refused(
            "insufficient_capacity", lambda: work.decide("approve", short), "现有 4"
        )
        work.decide("reject", short, reason="库存不足")
        assert work.issue("stock.bolt", 5)["reason"] == "库存不足"
        assert balances(pool)["stock.bolt"] == 4 and writes(pool, work.id) == 0


def revoked(args):
    """An approver loses the right between the approval and the write."""
    with deployment(args) as pool:
        provisioned(pool)
        work = Round(pool, "revoked")
        work.issue("stock.nut", 2)
        first = work.approve()
        ask(
            pool,
            pool.tokens["admin"],
            "access.revoke",
            principal="approver",
            role="approver",
            expected_epoch=1,
            command_id=uuid.uuid4().hex,
        )
        [again] = work.waiting(pool.second)
        assert again["earlier"][0] | {"at": 0, "ended_at": 0} == {
            "by": "approver",
            "reason": "approval_revoked",
            "at": 0,
            "ended_at": 0,
        }
        answer = work.issue("stock.nut", 2)
        assert answer["asked_again"] == "approval_revoked", answer
        assert balances(pool) == STOCK
        assert change(again) == change(first), "the same content, and another question"
        stale = lambda: work.decide("approve", first, pool.second)
        refused("approval_mismatch", stale)
        refused("denied", lambda: work.decide("approve", first))
        work.approve(pool.second)
        assert work.issue("stock.nut", 2)["status"] == "committed"
        assert balances(pool)["stock.nut"] == 8


def rejected(args):
    """A refusal is final for this call, and the agent learns the reason."""
    with deployment(args) as pool:
        provisioned(pool)
        work = Round(pool, "rejected")
        command = uuid.uuid4().hex
        work.issue("stock.bolt", 6, command_id=command)
        [item] = work.waiting()
        assert item["decisions"] == ["approve", "reject"]

        def turn():
            [line] = ask(pool, pool.tokens["admin"], "requests", request_id=work.id)[
                "items"
            ]
            return line["responsible"]

        assert turn() == "approver"
        for token in (pool.tokens["worker"], pool.tokens["requester"]):
            call = lambda token=token: work.decide("reject", item, token, reason="x")
            refused("denied", call)
        refused("invalid_reason", lambda: work.decide("reject", item))
        made = work.decide("reject", item, reason="本周盘点，最多领 2 个")
        assert work.decide("reject", item, reason="本周盘点，最多领 2 个") == made
        refused("approval_conflict", lambda: work.decide("approve", item))
        refused(
            "approval_conflict",
            lambda: work.decide("approve", item, pool.second),
        )
        assert not work.waiting() and not work.waiting(pool.second)
        assert turn() == "agent"
        answer = work.issue("stock.bolt", 6, command_id=command)
        assert (answer["status"], answer["reason"]) == (
            "rejected",
            "本周盘点，最多领 2 个",
        )
        assert work.issue("stock.bolt", 6, why="还是要")["status"] == "rejected"
        assert balances(pool) == STOCK
        work.issue("stock.bolt", 2)
        work.approve()
        assert work.issue("stock.bolt", 2)["status"] == "committed"
        # A new turn starts with everything that has been decided.
        work.hand_over()
        calls = {c["status"]: c for c in work.claim()["tool_calls"]}
        assert calls["rejected"]["reason"] == "本周盘点，最多领 2 个"
        assert calls["committed"]["parameters"]["count"] == 2
        work.deliver()
        assert balances(pool)["stock.bolt"] == 8


@contextlib.contextmanager
def unread(pool, token, method, **params):
    """Sends a call and closes the connection in the end without having read the answer."""
    body = json.dumps(
        {"method": "service." + method, "params": {**pool.scope, **params}}
    )
    data = body.encode()
    head = (
        f"POST /rpc HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\n"
        f"Content-Type: application/json\r\nContent-Length: {len(data)}\r\n\r\n"
    )
    place = pool.url.removeprefix("http://").split(":")
    with socket.create_connection((place[0], int(place[1]))) as line:
        line.sendall(head.encode() + data)
        yield


def repeats(args):
    """Lost answers, two instances, a new turn on another node, and a person who takes an hour."""
    with deployment(args) as pool:
        provisioned(pool)
        first = pool.url
        pool.start("control")
        work = Round(pool, "repeats")
        ours = {"command_id": uuid.uuid4().hex}
        with ThreadPoolExecutor(8) as many:
            urls = [first, pool.url] * 4
            same = lambda url: work.issue("stock.bolt", 2, url=url, **ours)
            assert len({json.dumps(a) for a in many.map(same, urls)}) == 1
            assert [e["type"] for e in pool.timeline(work.id)].count(
                "tool.proposed"
            ) == 1
            refused("idempotency_conflict", lambda: work.issue("stock.bolt", 3, **ours))
            refused(
                "idempotency_conflict",
                lambda: work.issue("stock.bolt", 2, why="anders", **ours),
            )
            # The agent goes away before anybody has looked. Nobody holds the round, and the
            # question is still there when the approver comes.
            work.hand_over()
            [item] = work.waiting()
            assert item["valid_until"] is None
            work.approve()
            for runtime in pool.runtimes:
                stop(runtime)
            pool.start("runtime")
            grant = work.claim()
            assert [c["status"] for c in grant["tool_calls"]] == ["approved"]
            # Another instance with another command, and the answer gets lost on the way.
            again = {"command_id": uuid.uuid4().hex}
            with unread(
                pool,
                pool.tokens["worker"],
                "agent.tool",
                request_id=work.id,
                round_id=work.round,
                grant=grant["grant"],
                tool="issue",
                parameters={"item": "stock.bolt", "count": 2, "why": "neu gesagt"},
                **again,
            ):
                until(lambda: writes(pool, work.id) == 1)
            one = lambda url: work.issue(
                "stock.bolt", 2, why="neu gesagt", url=url, **again
            )
            receipts = list(many.map(one, urls))
            assert all(r == receipts[0] for r in receipts)
            assert receipts[0]["status"] == "committed"
            assert work.issue("stock.bolt", 2, **ours) == receipts[0]
        # An approval that was not used ends with its turn.
        work.issue("stock.nut", 1)
        old = work.approve()
        work.hand_over()
        work.claim()
        assert work.issue("stock.nut", 1)["asked_again"] == "turn_ended"
        refused("approval_mismatch", lambda: work.decide("approve", old))
        assert work.issue("stock.bolt", 2)["status"] == "committed"
        assert balances(pool) == {**STOCK, "stock.bolt": 8, "issued": 2}
        assert writes(pool, work.id) == 1
        # The approver is faster than an agent that leaves in order to wait for him.
        quick = Round(pool, "quick")
        quick.issue("stock.bolt", 1)
        quick.approve()
        quick.hand_over(awaiting=True)
        assert [c["status"] for c in quick.claim()["tool_calls"]] == ["approved"]
        assert quick.issue("stock.bolt", 1)["status"] == "committed"
        quick.issue("stock.nut", 1)
        [item] = quick.waiting()
        quick.decide("reject", item, reason="nein")
        quick.hand_over(awaiting=True)
        assert quick.claim()["turn"] == 3
        assert quick.issue("stock.nut", 1)["status"] == "rejected"
        assert writes(pool, quick.id) == 1


def undone(args):
    """Two requests use the same tool in turns. One is taken back, the other stays."""
    with deployment(args) as pool:
        provisioned(pool)
        gone, kept = Round(pool, "gone"), Round(pool, "kept")

        def take(work, item, count):
            work.issue(item, count)
            work.approve()
            assert work.issue(item, count)["status"] == "committed"

        take(gone, "stock.bolt", 1)
        take(kept, "stock.bolt", 2)
        take(gone, "stock.bolt", 3)
        take(gone, "stock.nut", 5)
        take(kept, "stock.nut", 1)
        assert balances(pool) == {
            **STOCK,
            "stock.bolt": 4,
            "stock.nut": 4,
            "issued": 12,
        }
        pool.rpc("cancel", request_id=gone.id, command_id=uuid.uuid4().hex)
        assert pool.rpc("get", request_id=gone.id)["status"] == "cancelling"
        about = {"request_id": gone.id, "command_id": uuid.uuid4().hex}
        plan = pool.rpc("agent.review_rollback", "compensator", **about)
        assert change(plan["subject"]) == {
            "issued": (12, 3),
            "stock.bolt": (4, 8),
            "stock.nut": (4, 9),
        }
        take(kept, "stock.bolt", 1)
        token = pool.tokens["compensator"]
        undo = lambda plan: ask(
            pool, token, "agent.rollback", digest=plan["digest"], **about
        )
        refused("approval_mismatch", lambda: undo(plan))
        plan = pool.rpc("agent.review_rollback", "compensator", **about)
        assert undo(plan) == undo(plan)
        assert pool.rpc("get", request_id=gone.id)["status"] == "cancelled"
        # What is left is exactly what the other request has taken.
        assert balances(pool) == {**STOCK, "stock.bolt": 7, "stock.nut": 9, "issued": 4}
        kept.deliver()


def beside(args):
    """An agent's call waits for its request. Nobody else waits for the call."""
    with deployment(args, tools={"round.input": {"kind": "input"}}) as pool:
        open_pool(pool)
        slow, quick = Round(pool, "slow"), Round(pool, "quick")
        held = threading.Thread(
            target=pool.sql,
            args=(
                "BEGIN; SELECT 1 FROM runtime_record WHERE kind='request' "
                f"AND key='{slow.id}' FOR UPDATE; SELECT pg_sleep(1.5); COMMIT",
            ),
        )
        held.start()
        time.sleep(0.4)
        with ThreadPoolExecutor(1) as aside:
            waiting = aside.submit(slow.agent, "tool", tool="round.input")
            time.sleep(0.2)
            started = time.monotonic()
            assert quick.agent("tool", tool="round.input")["tool"] == "round.input"
            pool.submit("beside")
            took = time.monotonic() - started
            blocked = not waiting.done()
            assert waiting.result()["tool"] == "round.input"
        held.join()
        print(f"beside a waiting call: {took * 1000:.0f} ms", flush=True)
        assert blocked and took < 0.7, took


def together(args):
    """Calls, a handover and two approvers at once. Nothing is written after the handover."""
    with deployment(args) as pool:
        provisioned(pool)
        first = pool.url
        pool.start("control")
        for round_ in range(4):
            work = Round(pool, f"together {round_}")
            work.issue("stock.bolt", 1)
            [item] = work.waiting()

            def attempt(call):
                try:
                    return call()
                except Refused as error:
                    return error.code

            with ThreadPoolExecutor(12) as many:
                votes = [
                    many.submit(attempt, lambda t=t: work.decide("approve", item, t))
                    for t in (pool.tokens["approver"], pool.second)
                ]
                votes = [v.result() for v in votes]
                assert votes.count("approval_conflict") == 1, votes
                saved = work.agent("checkpoint", turn=1, message="m", context={"a": 1})
                calls = [
                    many.submit(
                        attempt,
                        lambda n=n: work.issue(
                            "stock.bolt", 1, url=[first, pool.url][n % 2]
                        ),
                    )
                    for n in range(10)
                ]
                left = many.submit(attempt, lambda: work.agent("yield", **saved))
                found = [c.result() for c in calls]
                assert left.result()["revoked"], left.result()
            done = {json.dumps(a) for a in found if not isinstance(a, str)}
            assert {a for a in found if isinstance(a, str)} <= {"stale", "denied"}, (
                found
            )
            assert len(done) <= 1, done
            kinds = [e["type"] for e in pool.timeline(work.id)]
            after = kinds[kinds.index("agent.yielded") :]
            assert not [k for k in after if k.startswith("tool.")], kinds
            assert kinds.count("tool.committed") == len(done)
            work.claim()
            answer = work.issue("stock.bolt", 1)
            if not done:
                assert answer["asked_again"] == "turn_ended"
                work.approve()
                answer = work.issue("stock.bolt", 1)
            assert answer["status"] == "committed" and writes(pool, work.id) == 1
            assert balances(pool)["stock.bolt"] == 9 - round_
        assert "deadlock" not in "".join(
            p.read_text(errors="replace") for p in pool.out.glob("*.log")
        )


def split(args):
    """The ledger in parts. The same calls, the same balances."""
    with deployment(args) as pool:
        first = provisioned(pool)
        first.issue("stock.bolt", 2)
        for process in [pool.control, *pool.runtimes]:
            stop(process)
        copy = [
            "docker",
            "cp",
            str(ROOT / "sql/runtime"),
            f"{pool.database}:/tmp/runtime",
        ]
        subprocess.run(copy, check=True, capture_output=True)
        scope = pool.sql("SELECT scope FROM runtime_authority")
        for script in ("backfill", "activate"):
            pool.sql(f"\\set scope '{scope}'\n\\i /tmp/runtime/{script}.sql\n")
        pool.control, pool.runtimes = pool.start("control"), [pool.start("runtime")]
        other = Round(pool, "other")
        other.issue("stock.bolt", 3)
        assert [change(w.waiting()[0])["stock.bolt"] for w in (first, other)] == [
            (10, 8),
            (10, 7),
        ]
        first.approve(), other.approve()
        assert first.issue("stock.bolt", 2)["status"] == "committed"
        assert other.issue("stock.bolt", 3)["asked_again"] == "resource_changed"
        other.approve()
        assert other.issue("stock.bolt", 3)["status"] == "committed"
        assert balances(pool) == {**STOCK, "stock.bolt": 5, "issued": 5}
        # A transfer in the database, which no call of the service made.
        pool.sql(exclusive("SELECT 1"))


def definitions(args):
    """A wrong definition stops every role before it does anything."""
    old = {
        "kind": "atomic",
        "changes": [{"resource": "issued", "expected": 1, "delta": 1}],
    }
    outside = json.loads(json.dumps(ISSUE))
    outside["changes"][1]["resource"] = "treasury"
    missing = json.loads(json.dumps(ISSUE))
    missing["changes"][0]["resource"]["parameter"] = "part"
    with deployment(args) as pool:
        open_pool(pool)
        for tool, *words in [
            (old, "expected", "parameters", "max_calls"),
            (outside, "treasury"),
            (missing, "part"),
        ]:
            cfg = json.loads(json.dumps(pool.cfg))
            cfg["agents"]["clerk"]["tools"]["issue"] = tool
            for role in ("control", "runtime"):
                path = pool.root / f"wrong-{uuid.uuid4().hex}.json"
                path.touch(mode=0o600)
                given = cfg if role == "control" else {**cfg, "tokens": None}
                path.write_text(json.dumps({**given, "node": "wrong"}))
                ended = subprocess.run(
                    [pool.host, "--role", role, "--port", "1"],
                    env={"DEVDESK_CLUSTER_CONFIG": str(path), "PATH": "/usr/bin:/bin"},
                    capture_output=True,
                    text=True,
                    timeout=30,
                    check=False,
                )
                said = ended.stdout + ended.stderr
                assert ended.returncode, said
                for word in ("invalid_agent_tool", "agents.clerk.tools.issue", *words):
                    assert word in said, (word, said)
        print(said.strip()[-400:], flush=True)


def harness(args):
    """The example adapter hands the definitions to the model and its choice to the service."""
    bridge = runpy.run_path(str(ROOT / "scripts/domain/agent_bridge.py"))
    with deployment(args) as pool:
        provisioned(pool)
        work = Round(pool, "harness")
        told = {}

        def model(name, prompt, data, timeout):
            told.update(prompt=prompt, data=data)
            return {
                "tool": "issue",
                "parameters": {"item": "stock.nut", "count": 1, "why": "y"},
            }

        turn = bridge["Turn"](pool.rpc, work.id, work.grant)
        turn.ask.__globals__["run_pi"] = model
        chosen = turn.ask("Decide.", {"title": "harness"}, tools=["issue"])
        for word in ("issue", ISSUE["description"], '"maximum": 6', "stock.nut"):
            assert word in told["prompt"], (word, told["prompt"])
        assert "treasury" not in told["prompt"]
        asked = turn.use(**chosen)
        assert asked["status"] == "awaiting_approval"
        work.approve()
        assert turn.use(**chosen)["status"] == "committed"
        assert balances(pool)["stock.nut"] == 9


def card(args):
    """An approver sees and decides the writes of an agent on the page."""
    built = ROOT / "web/dist/core"
    assert (built / "cluster.html").exists(), "npm --prefix web run build:core"
    with deployment(args, web_root=str(built)) as pool:
        provisioned(pool)
        one, two = Round(pool, "登记甲批零件"), Round(pool, "登记乙批零件")
        one.issue("stock.bolt", 6, why="甲批装配要用 6 个螺栓")
        two.issue("stock.nut", 2, why="乙批缺 2 个螺母")
        two.approve()
        third = Round(pool, "登记丙批零件")
        third.issue("stock.nut", 1), third.approve(), third.issue("stock.nut", 1)
        assert two.issue("stock.nut", 2)["asked_again"] == "resource_changed"
        given = {
            "url": pool.url,
            "scope": pool.scope,
            "token": pool.tokens["approver"],
            "requests": [one.id, two.id],
            "out": str(pool.out),
        }
        done = subprocess.run(
            [
                "node",
                "--input-type=module",
                "-e",
                Path(__file__).with_suffix(".mjs").read_text(),
            ],
            cwd=ROOT / "web",
            input=json.dumps(given),
            text=True,
            capture_output=True,
            check=False,
            timeout=120,
        )
        assert done.returncode == 0, done.stderr[-3000:]
        refusal = one.issue("stock.bolt", 6, why="甲批装配要用 6 个螺栓")
        assert (refusal["status"], refusal["reason"]) == (
            "rejected",
            "本周盘点，最多领 2 个",
        )
        assert two.issue("stock.nut", 2)["status"] == "committed"
        assert balances(pool) == {**STOCK, "stock.nut": 7, "issued": 3}


CASES = {
    "serves": serves,
    "contention": contention,
    "parameters": parameters,
    "moved": moved,
    "revoked": revoked,
    "rejected": rejected,
    "repeats": repeats,
    "undone": undone,
    "beside": beside,
    "together": together,
    "split": split,
    "definitions": definitions,
    "harness": harness,
    "card": card,
}

if __name__ == "__main__":
    main(__doc__, CASES)
