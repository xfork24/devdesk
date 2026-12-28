"""The people, the agent and the stock of runtime_tools.py."""

import json
import secrets
import urllib.error
import urllib.request
import uuid

from runtime_scenes import scene

HANDLER = """
handlers["intake-register.register"] = ({ input, state, receipt }) => state
  ? { state: { stage: "done" }, effect: { kind: "complete", files: [],
      result: { title: input.title, confirmed: false, note: receipt.delivery.note } } }
  : { state: { stage: "clerk" }, effect: { kind: "workflow", operation: "clerk", input } };
"""
STOCK = {"stock.bolt": 10, "stock.nut": 10, "issued": 0, "treasury": 1000}
ISSUE = {
    "kind": "atomic",
    "description": "从库存领用零件，并记入已领用数量。",
    "parameters": {
        "type": "object",
        "additionalProperties": False,
        "required": ["item", "count", "why"],
        "properties": {
            "item": {
                "type": "string",
                "title": "零件",
                "enum": ["stock.bolt", "stock.nut"],
            },
            "count": {
                "type": "integer",
                "title": "数量",
                "minimum": 1,
                "maximum": 6,
            },
            "why": {"type": "string", "title": "理由", "maxLength": 200},
        },
    },
    "resources": ["stock.bolt", "stock.nut", "issued"],
    "changes": [
        {
            "resource": {"parameter": "item"},
            "delta": {"parameter": "count", "times": -1},
        },
        {"resource": "issued", "delta": {"parameter": "count"}},
    ],
    "reason": "why",
    "max_calls": 3,
}
TOOLS = {"round.input": {"kind": "input"}, "issue": ISSUE}


def customize(package, manifest):
    target = "workflow.step.dispatch"
    manifest["requires"]["rpc"] = sorted({target, *manifest["requires"]["rpc"]})
    service = manifest["services"][0]
    service["operations"] = {
        "clerk": {
            "kind": "command",
            "target": target,
            "effect": "workflow",
            "input_schema": service["input_schema"],
            "fixed": {"role": "clerk", "spec": "note"},
        }
    }
    service["resources"]["note"] = {
        "type": "object",
        "required": ["note"],
        "additionalProperties": False,
        "properties": {"note": {"type": "string", "maxLength": 200}},
    }
    with (package / "runtime/worker.mjs").open("a") as worker:
        worker.write(HANDLER)


def deployment(args, tools=TOOLS, change=customize, **settings):
    agents = {"clerk": {"principal": "agent-7", "model": "none", "tools": tools}}
    return scene(
        args,
        change=change,
        agents=agents,
        **({"agent_inventory": STOCK} if tools is TOOLS else {}),
        **settings,
    )


class Refused(AssertionError):
    def __init__(self, status, error):
        super().__init__(status, error)
        self.code = error["data"]["code"]
        self.reason = error.get("message", "")


def ask(pool, token, method, url=None, **params):
    request = urllib.request.Request(
        (url or pool.url) + "/rpc",
        data=json.dumps(
            {"method": "service." + method, "params": {**pool.scope, **params}}
        ).encode(),
        headers={
            "Content-Type": "application/json",
            "Authorization": "Bearer " + token,
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            return json.load(response)["result"]
    except urllib.error.HTTPError as error:
        raise Refused(error.code, json.load(error)["error"]) from error


def refused(code, call, *words):
    try:
        found = call()
    except Refused as error:
        assert error.code == code, error
        for word in words:
            assert word in error.reason, error
        return error
    raise AssertionError(f"{code} expected, not {found}")


def open_pool(pool, runtimes=1):
    """The people and the agent of a scene, and the stock they work with."""
    pool.cfg["tokens"][pool.tokens["worker"]] = {
        "role": "agent",
        "principal": "agent-7",
    }
    pool.second = secrets.token_hex(24)
    pool.cfg["tokens"][pool.second] = {"role": "approver", "principal": "second"}
    pool.control = pool.start("control")
    pool.runtimes = [pool.start("runtime") for _ in range(runtimes)]


def provisioned(pool, runtimes=1):
    open_pool(pool, runtimes)
    first = Round(pool, "stock")
    pool.rpc("agent.provision", "admin", request_id=first.id, round_id=first.round)
    assert balances(pool) == STOCK
    return first


LEDGER = """
SELECT runtime_snapshot(scope) FROM runtime_layout WHERE phase='active' UNION ALL
SELECT body FROM runtime_record WHERE kind='meta' AND key='transactions' AND body ? 'inventory'
"""


def accounts(pool):
    return json.loads(pool.sql(LEDGER))["inventory"]


def balances(pool):
    return {name: row["available"] for name, row in accounts(pool).items()}


def writes(pool, rid):
    return [e["type"] for e in pool.timeline(rid)].count("tool.committed")


class Round:
    """One request in the hands of the agent."""

    def __init__(self, pool, title):
        self.pool = pool
        self.id = pool.submit(title)
        pool.wait(self.id, "waiting_agent")
        self.claim()

    def claim(self):
        self.grant = self.pool.rpc(
            "agent.claim", "worker", request_id=self.id, command_id=uuid.uuid4().hex
        )
        self.round = self.grant["round_id"]
        return self.grant

    def agent(self, method, url=None, **params):
        named = {"command_id": uuid.uuid4().hex, "grant": self.grant["grant"]}
        if method in ("tool", "yield", "checkpoint"):
            named["round_id"] = self.round
        return ask(
            self.pool,
            self.pool.tokens["worker"],
            "agent." + method,
            url,
            request_id=self.id,
            **{**named, **params},
        )

    def issue(self, item, count, why="装配需要", **params):
        given = {"item": item, "count": count, "why": why}
        return self.agent("tool", tool="issue", parameters=given, **params)

    def waiting(self, token=None):
        """What an approver finds on the desk for this request."""
        token = token or self.pool.tokens["approver"]
        return ask(self.pool, token, "approvals", request_id=self.id)["items"]

    def decide(self, method, item, token=None, **params):
        return ask(
            self.pool,
            token or self.pool.tokens["approver"],
            f"agent.{method}_tool",
            request_id=self.id,
            round_id=self.round,
            call=item["call"],
            digest=item["digest"],
            **params,
        )

    def approve(self, token=None):
        [item] = self.waiting(token)
        self.decide("approve", item, token)
        return item

    def hand_over(self, **params):
        saved = self.agent(
            "checkpoint",
            turn=self.grant["turn"],
            message="saved",
            context={"at": "asked"},
        )
        return self.agent("yield", **saved, **params)

    def deliver(self, note="done"):
        assert self.agent("deliver", delivery={"note": note})["accepted"]
        return self.pool.wait(self.id, "completed")


def change(item):
    return {c["resource"]: (c["before"], c["after"]) for c in item["changes"]}
