"""Run the same public inspection sample with two separate leased workers."""

import base64
import json
from hashlib import sha256
from io import BytesIO
from pathlib import Path
from urllib import request

from runtime_inspection import DATE, SERVICE, check, pending_cells, sample, uid, wait


class Cluster:
    def __init__(self, url, token, scope):
        self.url = url
        self.token = token
        self.scope = scope

    def rpc(self, method, **params):
        body = {"method": f"service.{method}", "params": {**self.scope, **params}}
        headers = {
            "Authorization": f"Bearer {self.token}",
            "Content-Type": "application/json",
        }
        req = request.Request(
            self.url + "/rpc", data=json.dumps(body).encode(), headers=headers
        )
        with request.urlopen(req, timeout=90) as response:
            reply = json.load(response)
        assert "result" in reply, reply.get("error")
        return reply["result"]

    def stream(self, method, *, request_id, file_id, revision):
        assert method == "file" and revision == 1
        result = self.rpc("download", request_id=request_id, file_id=file_id)
        return BytesIO(base64.b64decode(result["content_base64"], validate=True))


def begin(url, token, scope, out: Path):
    assert scope["service"] == SERVICE
    out.mkdir(exist_ok=True, parents=True)
    image, fields, expected = sample(out, seed=2604)
    client = Cluster(url, token, scope)
    data = image.read_bytes()
    upload = client.rpc(
        "upload",
        name=image.name,
        media_type="image/png",
        content_base64=base64.b64encode(data).decode(),
    )
    args = {
        "request_key": uid(),
        "input": {"inspection_date": DATE},
        "files": [upload["file_id"]],
        "interaction_mode": "interactive",
    }
    rid = client.rpc("submit", **args)["request_id"]
    assert client.rpc("submit", **args)["request_id"] == rid
    review = wait(client, rid, ["waiting_interaction"], timeout=180)["interaction"]
    assert review["role"] == "requester" and "confirm" in review["actions"]
    pending_cells(review, expected)
    return {
        "request_id": rid,
        "interaction": review,
        "fields": fields,
        "expected": expected,
        "image": sha256(data).hexdigest(),
    }


def resume(url, token, scope, out: Path, state, browser=None):
    client = Cluster(url, token, scope)
    rid = state["request_id"]
    review = client.rpc("get", request_id=rid)["interaction"]
    assert review == state["interaction"]
    # Exercise an explicit requester correction on one flagged cell. No
    # expected values for any of the other cells are supplied to the worker.
    flagged = pending_cells(review, state["expected"])
    key = flagged[0].split(":", 1)[1]
    expected = dict(state["expected"])
    expected[key] = expected[key] + "-R"
    reply = {
        "command_id": uid(),
        "request_id": rid,
        "interaction_id": review["interaction_id"],
        "revision": review["revision"],
        "action": "confirm",
        "answer": {"values": {f"0:{key}": expected[key]}},
    }
    if browser:
        from runtime_desk import run_page

        posted = run_page(
            browser,
            "inspection",
            [rid],
            {"requester": token},
            correction={
                "key": flagged[0],
                "before": state["expected"][key],
                "after": expected[key],
                "count": len(flagged),
            },
        )
        reply = posted["params"]
        assert reply["interaction_id"] == review["interaction_id"]
        assert reply["answer"]["values"][flagged[0]] == expected[key]
    else:
        client.rpc("respond", **reply)
    client.rpc("respond", **reply)
    snapshot = wait(client, rid, ["completed"])
    summary = check(out, client, snapshot, 1, "formal", state["fields"], expected)
    summary.update(
        browser=bool(browser), corrected=key, pending=len(flagged), image=state["image"]
    )
    (out / "inspection-cluster.json").write_text(json.dumps(summary, indent=2) + "\n")
    return summary


def quotas(pool):
    """Two nodes, a single slot, and two calls' worth of internal OCR budget."""
    from domain_runtime import until

    pool.start("control")
    policy = {
        "enabled": True,
        "concurrency": 1,
        "budget_micros": 16,
        "candidates": [
            {
                "contract": "ocr/1",
                "capabilities": ["image-input"],
                "provider": "ocr.local/1",
                "kind": "local_model",
                "deployment": "local",
                "model": "glm-ocr:latest",
                "revision": "1",
                "region": "local",
                "healthy": True,
                "available": 1,
                "cost_micros": 1,
                "latency_ms": 120,
            }
        ],
    }
    auth = pool.rpc("providers", "admin")

    def update(rev, enabled):
        return pool.rpc(
            "providers.update",
            "admin",
            expected_revision=rev,
            policy={**policy, "enabled": enabled},
            command_id=uid(),
        )

    auth = update(auth["revision"], True)
    pool.start("runtime")
    pool.start("runtime")
    image, _, _ = sample(pool.out, seed=2604)
    upload = pool.rpc(
        "upload",
        name=image.name,
        media_type="image/png",
        content_base64=base64.b64encode(image.read_bytes()).decode(),
    )

    def submit():
        args = {
            "request_key": uid(),
            "input": {"inspection_date": DATE},
            "files": [upload["file_id"]],
            "interaction_mode": "interactive",
        }
        result = pool.rpc("submit", **args)
        assert pool.rpc("submit", **args) == result
        return result["request_id"]

    ids = [submit(), submit()]
    for rid in ids:
        pool.wait(rid, "waiting_interaction")
    histories = [pool.rpc("events", "admin", request_id=rid) for rid in ids]
    deferred = sum(
        e["type"] == "effect.deferred" for history in histories for e in history
    )
    nodes = {
        e["node"]
        for history in histories
        for e in history
        if e["type"] == "request.started"
    }
    assert deferred > 0 and len(nodes) == 2, (deferred, nodes)
    for rid in ids:
        state = pool.rpc("providers", "admin", request_id=rid, step=0)
        assert state["reserved_micros"] == 16 and state["running"] == 0
        assert state["binding"]["provider"] == "ocr.local/1"
        assert (
            state["binding"]["estimated_micros"] == 8
            and "receipt" not in state["binding"]
        )
        pool.rpc("cancel", request_id=rid, command_id=uid())

    def fail():
        rid = submit()
        return until(lambda: pool.rpc("get", request_id=rid)["error"], 60)["code"]

    assert fail() == "blocked"
    auth = update(auth["revision"], False)
    assert fail() == "ocr_revoked"
    assert auth["reserved_micros"] == 16
    summary = {
        "nodes": len(nodes),
        "deferred": deferred,
        "charged_units": 16,
        "over_budget_denied": True,
        "revoked": True,
    }
    (pool.out / "provider-quota.json").write_text(json.dumps(summary, indent=2) + "\n")
    return summary
