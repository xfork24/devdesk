"""Compare public, causal milestones for the identical ZIP through both hosts."""

import hashlib
import json
from pathlib import Path

from domain_services import (
    REGISTER,
    Client,
    External,
    activate,
    grants,
    rejected,
    start,
    stop,
    uid,
    wait,
)


def trace(client, reviewer, other):
    result = []
    for mode in ["confirm", "cancel", "silent", "file"]:
        args = {
            "request_key": uid(),
            "input": {"title": "file-parity" if mode == "file" else "handoff"},
            "interaction_mode": "none" if mode in ("silent", "file") else "interactive",
        }
        receipt = client.rpc("submit", **args)
        rid = receipt["request_id"]
        assert client.rpc("submit", **args)["request_id"] == rid
        rejected(lambda rid=rid: other.rpc("get", request_id=rid))
        rejected(
            lambda args=args: client.rpc(
                "submit", **{**args, "input": {"title": "changed"}}
            )
        )
        events = ["accepted"]
        if mode in ("confirm", "cancel"):
            interaction = wait(client, rid, ["waiting_interaction"])["interaction"]
            assert (
                interaction["role"] == "reviewer"
                and interaction["data"]["title"] == "handoff"
            )
            events.append("reviewer.required")
            reply = {
                "command_id": uid(),
                "request_id": rid,
                "interaction_id": interaction["interaction_id"],
                "revision": interaction["revision"],
                "action": "confirm",
                "answer": {},
            }
            rejected(lambda reply=reply: client.rpc("respond", **reply))
            if mode == "cancel":
                client.rpc("cancel", request_id=rid, command_id=uid())
            else:
                reviewer.rpc("respond", **reply)
                events.append("confirmed")
        terminal = "cancelled" if mode == "cancel" else "completed"
        snap = wait(client, rid, [terminal])
        if mode == "file":
            files = [file for file in snap["files"] if file["kind"] == "final"]
            assert len(files) == 1
            item = files[0]
            with client.stream(
                "file",
                request_id=rid,
                file_id=item["file_id"],
                revision=item["revision"],
            ) as response:
                body = response.read()
            assert body == "来件登记".encode()
            assert hashlib.sha256(body).hexdigest() == item["sha256"]
            events.append(item["sha256"])
        events.append(terminal)
        with client.stream("events", request_id=rid, cursor=0) as response:
            history = [
                json.loads(line[5:]) for line in response if line.startswith(b"data:")
            ]
        if mode == "file":
            types = [r["type"] for r in history]
            assert (
                types.count("file.available") == 1
                and types.index("file.available") < len(types) - 1
            )
        assert history[-1]["type"] == "request." + terminal
        assert len([r for r in history if r["type"] == "request." + terminal]) == 1
        result.append(
            {
                "mode": mode,
                "milestones": events,
                "terminal": snap["status"],
                "result": snap.get("result"),
                "events": [r["type"] for r in history],
            }
        )
    return result


def parity(pool):
    service = pool.cfg["service"]
    assert service == REGISTER
    package = Path(pool.cfg["packages"][pool.cfg["digest"]])
    host, origin = start(pool.host, pool.root / "dev", None, pool.out)
    try:
        admin = Client(origin, timeout=90)
        project = activate(admin, package, service)
        people = grants(admin, {service: project})
        local = trace(*[people[actor][service] for actor in ["alice", "editor", "bob"]])
    finally:
        stop(host)
    import secrets

    token = secrets.token_hex(24)
    pool.cfg["tokens"][token] = {"role": "requester", "principal": "bob"}
    pool.start("control")
    pool.start("runtime")
    cluster = trace(
        *[
            External(pool.url, pool.scope, bearer)
            for bearer in [pool.tokens["requester"], pool.tokens["reviewer"], token]
        ]
    )
    (pool.out / "parity.json").write_text(
        json.dumps(
            {"digest": pool.cfg["digest"], "local": local, "cluster": cluster}, indent=2
        )
    )
    for a, b in zip(local, cluster, strict=True):
        assert all(
            a[k] == b[k] for k in ("mode", "milestones", "terminal", "result")
        ), (a, b)
    print(
        "Development and cluster: matching outcomes, denial, approval and cancellation"
    )
