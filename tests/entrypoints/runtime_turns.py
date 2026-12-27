"""Turns of agents as an executor sees them: found, given back, waited for, lost and taken up.

The scenario plays the executor through the public interface, so neither a container nor a model
is needed. runtime_executor.py runs the real one.
"""

import contextlib
import json
import subprocess
import time
import urllib.request
import uuid

from domain_runtime import until
from runtime_scenes import main
from runtime_tools_kit import (
    Refused,
    Round,
    ask,
    balances,
    customize,
    deployment,
    open_pool,
    provisioned,
    refused,
)


class Turn(Round):
    """A round whose model calls are reported one by one."""

    def claim(self):
        self.grant = ask(
            self.pool,
            self.pool.tokens["worker"],
            "agent.claim",
            request_id=self.id,
            command_id=uuid.uuid4().hex,
            recorded=True,
        )
        self.round = self.grant.get("round_id", getattr(self, "round", None))
        return self.grant

    def agent(self, method, url=None, **params):
        if method in ("send", "settle", "release", "status"):
            params = {"round_id": self.round, **params}
        return super().agent(method, url, **params)

    def send(self, call=None):
        call = call or uuid.uuid4().hex
        assert self.agent("send", call=call)["permitted"]
        return call

    def answered(self, call, context=None, micros=None):
        more = {} if context is None else {"context": context}
        usage = {"input": 100, "cached": 0, "output": 10, "micros": micros}
        return self.agent("settle", call=call, outcome="answered", usage=usage, **more)

    def lapse(self):
        """The executor is gone: nothing is heard of it until its grant has run out."""
        time.sleep(max(0, (self.grant["until"] - self.grant["at"]) / 1000) + 0.3)


def look(pool, token=None):
    return ask(pool, token or pool.tokens["worker"], "agent.waiting")


def listed(pool):
    return [item["request_id"] for item in look(pool)["items"]]


def feed(pool, cursor, wait=20):
    """Waits like an executor does, on a connection that rings."""
    place = "&".join(f"{k}={v}" for k, v in pool.scope.items())
    call = urllib.request.Request(
        f"{pool.url}/service/feed?{place}&cursor={cursor}&wait={wait}",
        headers={"Authorization": "Bearer " + pool.tokens["worker"]},
    )
    with urllib.request.urlopen(call, timeout=wait + 10) as answer:
        return json.load(answer)


def tokens(pool):
    """A second agent principal that is bound to nothing."""
    pool.stranger = uuid.uuid4().hex + uuid.uuid4().hex
    pool.cfg["tokens"][pool.stranger] = {"role": "agent", "principal": "agent-8"}


def found(args):
    """An executor learns of its rounds, of nobody else's, and without asking again and again."""
    with deployment(args) as pool:
        tokens(pool)
        open_pool(pool)
        first = look(pool)
        assert first["items"] == [] and first["next_at"] is None, first
        began = time.monotonic()
        secret = "登记 9f1c 的合同"
        rid = pool.submit(secret)
        seen = {"next_cursor": first["feed_cursor"]}
        while not listed(pool):
            seen = feed(pool, seen["next_cursor"])
            assert seen["items"] == [], "the feed tells an agent nothing about a request"
        assert time.monotonic() - began < 15
        [item] = look(pool)["items"]
        assert item["request_id"] == rid and item["models"] == ["none"], item
        assert secret not in json.dumps(look(pool), ensure_ascii=False)
        assert look(pool, pool.stranger)["items"] == []
        for role in ("requester", "approver", "admin"):
            refused("denied", lambda role=role: look(pool, pool.tokens[role]))
        work = Turn.__new__(Turn)
        work.pool, work.id = pool, rid
        work.claim()
        assert work.grant["input"] == {"title": secret}
        assert work.grant["spec"]["required"] == ["note"], "the agent knows what to deliver"
        held = look(pool)
        assert held["items"] == [] and held["next_at"] == work.grant["until"]
        assert work.agent("status")["live"]
        assert not work.agent("status", grant="another-grant")["live"]
        work.deliver()
        assert look(pool)["next_at"] is None and not work.agent("status")["live"]


def waits(args):
    """Asking a person ends the turn, costs none of the turns, and holds nothing meanwhile."""
    with governed(args, provider(budget=1000, available=1)) as pool:
        pool.cfg["agents"]["clerk"]["max_turns"] = 2
        provisioned(pool).deliver()
        work = Turn(pool, "asks three times")
        for count in (1, 2, 3):
            work.answered(work.send(), {"at": count})
            asked = work.issue("stock.bolt", count)
            assert asked["status"] == "awaiting_approval", asked
            work.hand_over()
            assert listed(pool) == [], "nobody has to look at it before the decision"
            before = look(pool)
            assert before["next_at"] is None, "and there is no time by which one has to"
            assert "agent_turn_unresolved" not in pool.rpc("health", "admin")["alerts"]
            # The person takes the time a person takes. Another request uses the only slot.
            other = Turn(pool, "meanwhile")
            other.answered(other.send(), {"at": 0})
            other.deliver()
            cursor = look(pool)["feed_cursor"]
            work.approve()
            feed(pool, cursor)
            until(lambda: listed(pool) == [work.id])
            grant = work.claim()
            assert grant["context"] == {"at": "asked"}
            assert [c["status"] for c in grant["tool_calls"]].count("approved") == 1
            assert work.issue("stock.bolt", count)["status"] == "committed"
        assert work.grant["turn"] == 4, "more turns than max_turns, all of them waits"
        assert balances(pool)["stock.bolt"] == 4
        # Handing over without a question still counts.
        work.hand_over()
        work.claim()
        saved = work.agent("checkpoint", turn=5, message="m", context={"a": 1})
        refused("turn_limit", lambda: work.agent("yield", **saved))
        work.deliver()


def execution_v1(package, manifest):
    """Only a package that asks for `agent/1` has its models chosen and paid by a budget."""
    customize(package, manifest)
    manifest["services"][0]["resources"]["execution_v1"] = {
        "version": 1,
        "effects": ["workflow", "complete"],
        "roles": ["clerk"],
        "agents": ["agent-7"],
        "models": ["none"],
        "tools": ["round.input", "issue"],
        "capabilities": ["agent/1"],
        "provider_requirements": {
            "agent": {
                "contract": "agent/1",
                "capabilities": ["work"],
                "regions": ["here"],
                "allow_external": True,
                "strategy": "cost",
            }
        },
    }


@contextlib.contextmanager
def governed(args, providers, **settings):
    """The same service, with its model chosen by the deployment and paid from a budget."""
    with deployment(args, change=execution_v1, agent_providers=providers, **settings) as pool:
        keys = ("service", "version", "agents", "agent_providers", "agent_inventory")
        public = {key: pool.cfg[key] for key in keys}
        path = pool.root / "public-profile"
        path.write_text(json.dumps(public))
        package = pool.cfg["packages"][pool.cfg["digest"]]
        command = [pool.host, "--role", "preflight", "--target", path, "--zip", package]
        found = json.loads(subprocess.check_output([*command, "--inventory"]))
        rows = found["inventory"]["services"].values()
        pool.cfg["capability_snapshot"] = {
            "version": 1,
            "source": "test",
            "expires_at": int(time.time() * 1000) + 3_600_000,
            "grants": sorted({name for row in rows for name in row["needs"]}),
        }
        yield pool


def account(pool):
    return json.loads(
        pool.sql("SELECT body FROM runtime_record WHERE kind='agent_budget'")
    )


def costs(pool, rid):
    rows = pool.sql(
        "SELECT coalesce(json_agg(body),'[]') FROM runtime_record "
        f"WHERE kind='agent_cost' AND body->>'request'='{rid}'"
    )
    return json.loads(rows)


def provider(budget, available=4, cost=4):
    return {
        "clerk": {
            "budget_micros": budget,
            "candidates": [
                {
                    "contract": "agent/1",
                    "capabilities": ["work"],
                    "authorized": True,
                    "available": available,
                    "healthy": True,
                    "region": "here",
                    "cost_micros": cost,
                    "latency_ms": 10,
                    "deployment": "external",
                    "revision": "1",
                    "model": "none",
                    "provider": "stand-in",
                }
            ],
        }
    }


def quick(pool, grant_ms=1500):
    pool.cfg["agents"]["clerk"]["grant_ms"] = grant_ms


def unresolved(pool, rid):
    health = pool.rpc("health", "admin")
    rows = [r for r in health["agents"]["unresolved"] if r["request_id"] == rid]
    assert bool(rows) <= ("agent_turn_unresolved" in health["alerts"])
    return rows


def lost(args):
    """Every state in which an executor can disappear, and who may go on."""
    with deployment(args) as pool:
        quick(pool)
        provisioned(pool).deliver()

        def disappears(title, act=lambda work: None):
            work = Turn(pool, title)
            act(work)
            assert listed(pool) == [], "nobody takes a round that is held"
            work.lapse()
            return work

        def goes_on(work, proof, context):
            assert listed(pool) == [work.id] and not unresolved(pool, work.id)
            old = dict(work.grant)
            grant = work.claim()
            assert (grant["turn"], grant["context"]) == (old["turn"] + 1, context)
            round_ = pool.row(work.id)["round"]
            assert round_["resolution"]["proof"] == proof
            assert "agent.resumed" in [e["type"] for e in pool.timeline(work.id)]
            # Whoever was slow, and not gone, can neither send, write nor deliver any more.
            late = dict(grant=old["grant"])
            for call in (
                lambda: work.agent("send", call="late", **late),
                lambda: work.agent("deliver", delivery={"note": "late"}, **late),
                lambda: work.issue("stock.bolt", 1, **late),
            ):
                try:
                    call()
                except Refused as error:
                    assert error.code in ("stale", "denied"), error
                else:
                    raise AssertionError("a lost turn went on")
            work.deliver()

        def stays(work, *words):
            assert listed(pool) == []
            [row] = unresolved(pool, work.id)
            for word in words:
                assert word in row["message"], row
            refused("needs_reconciliation", work.claim)

        goes_on(disappears("before any call"), "no_model_call", {})
        goes_on(
            disappears(
                "refused by the provider",
                lambda w: w.agent("settle", call=w.send(), outcome="refused"),
            ),
            "no_model_call",
            {},
        )
        goes_on(
            disappears(
                "answered and kept", lambda w: w.answered(w.send(), {"said": "x"})
            ),
            "answers_recorded",
            {"said": "x"},
        )
        stays(disappears("in the middle of a call", lambda w: w.send()), "结果不明")
        stays(
            disappears("answered, not kept", lambda w: w.answered(w.send())), "没有保存"
        )

        def twice(work):
            work.answered(work.send(), {"said": "one"})
            work.send()

        stays(disappears("in the second call", twice), "结果不明")

        def unclear(work):
            work.agent("settle", call=work.send(), outcome="unknown", code="timeout")
            refused("model_call_open", work.send)

        work = disappears("nobody knows", unclear)
        stays(work, "结果不明")
        shown = pool.rpc("get", request_id=work.id)["last_step_error"]
        assert shown["code"] == "model_outcome_unknown", shown
        # A person closes it, and only then does it end.
        pool.rpc(
            "agent.reconcile",
            "admin",
            request_id=work.id,
            round_id=work.round,
            decision="close_without_retry",
            evidence="provider console",
        )
        assert not unresolved(pool, work.id)
        # An executor that does not report its calls proves nothing by its silence.
        old = Round(pool, "an executor of the old kind")
        time.sleep(1.8)
        assert listed(pool) == []
        refused("needs_reconciliation", lambda: Turn.claim(old))

        # Gone after the question and before the handover: the question can be answered again.
        def asks(work):
            work.answered(work.send(), {"said": "asks"})
            work.issue("stock.nut", 1)

        work = disappears("asked and gone", asks)
        assert listed(pool) == [work.id]
        assert work.claim() == {"claimed": False, "reason": "awaiting_approval"}
        assert listed(pool) == []
        work.approve()
        assert listed(pool) == [work.id]
        assert work.claim()["context"] == {"said": "asks"}
        assert work.issue("stock.nut", 1)["status"] == "committed"
        work.deliver()


def obstacles(args):
    """A provider that is down costs nothing and is waited out. Nobody else's model is used."""
    with governed(args, provider(budget=1000, available=2)) as pool:
        provisioned(pool).deliver()
        charged = lambda: account(pool)["charged"]
        before = charged()
        work = Turn(pool, "provider is down")
        for time_ in (1, 2):
            work.agent("settle", call=work.send(), outcome="refused", code="http_503")
            back = work.agent(
                "release",
                turn=work.grant["turn"],
                code="model_unavailable",
                message="503",
            )
            assert listed(pool) == []
            assert look(pool)["next_at"] == back["retry_at"]
            shown = pool.rpc("get", request_id=work.id)
            assert shown["status"] == "waiting_agent"
            assert shown["last_step_error"]["code"] == "model_unavailable", shown
            [row] = pool.rpc("health", "admin")["agents"]["set_back"]
            assert row["times"] == time_
            assert charged() == before, "what was never sent is not charged"
            work.claim()
        work.answered(work.send(), {"said": "x"})
        refused(
            "needs_reconciliation",
            lambda: work.agent(
                "release", turn=work.grant["turn"], code="model_unavailable"
            ),
        )
        work.deliver()
        assert "last_step_error" not in pool.row(work.id)
        refused_by_spec(pool)


def refused_by_spec(pool):
    work = Turn(pool, "nonsense")
    ack = work.agent("deliver", delivery={"note": 7}, note="max_tokens")
    assert not ack["accepted"] and "note" in ack["detail"], ack
    row = pool.rpc("get", request_id=work.id)
    assert row["status"] == "failed" and row["error"]["code"] == "delivery_rejected"


def budget(args):
    """What the gateway counts is held against the reservation, before the next call leaves."""
    with governed(args, provider(budget=26, cost=4)) as pool:
        provisioned(pool).deliver()
        charged = lambda: account(pool)["charged"]
        assert charged() == 4, "an executor that reports nothing is charged with the estimate"
        work = Turn(pool, "costs more than it was thought to")
        assert charged() == 8
        work.answered(work.send(), {"said": 1}, micros=3)
        first = work.send()
        assert charged() == 8, "still within the reservation"
        work.answered(first, {"said": 2}, micros=9)
        second = work.send()
        assert charged() == 20, "12 counted: the reservation follows, and 4 for the next"
        work.answered(second, {"said": 3}, micros=1)
        third = work.send()
        assert charged() == 20
        work.answered(third, {"said": 4}, micros=9)
        refused("budget_exceeded", work.send)
        work.deliver()
        assert charged() == 26, "22 counted by the gateway, and 4 before"
        [row] = costs(pool, work.id)
        assert row["counted"]["micros"] == 22 and row["counted"]["sent"] == 4, row
        assert row["exceeded"] and row["charge"] == 22, row
        assert account(pool)["slots"] == {}


CASES = {"found": found, "waits": waits, "lost": lost, "obstacles": obstacles, "budget": budget}

if __name__ == "__main__":
    main(__doc__, CASES)
