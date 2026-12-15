"""G4–G6. Keep request controls available under stream pressure and revocation."""

import argparse
import json
import tempfile
from contextlib import ExitStack
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import urlencode

from domain_services import (
    REGISTER,
    ROOT,
    Client,
    External,
    activate,
    grants,
    rejected,
    start,
    stop,
    uid,
    wait,
    write,
)


def run(admin, package, out):
    ctx = activate(admin, package, REGISTER)
    users = grants(admin, {REGISTER: ctx})
    alice = users["alice"][REGISTER]
    reviewer = users["editor"][REGISTER]
    other = users["bob"][REGISTER]
    materials = alice.rpc(
        "submit",
        input={"title": "waiting"},
        interaction_mode="interactive",
        request_key=uid(),
    )
    rid = materials["request_id"]
    waiting = wait(alice, rid, ["waiting_interaction"])
    rejected(lambda: other.stream("events", request_id=rid))
    forged = External(admin.origin, {**ctx, "project_id": uid()}, alice.token)
    rejected(lambda: forged.rpc("get", request_id=rid))
    wrong = External(admin.origin, {**ctx, "version": 2}, alice.token)
    rejected(lambda: wrong.rpc("get", request_id=rid))
    assert (
        not wrong.rpc("list")["items"] or wrong.rpc("list")["items"][0]["version"] == 1
    )
    rejected(lambda: alice.fetch("/events"))
    for method in [
        "service.grant",
        "query.workspace",
        "domain.entity.put",
        "workflow.step.confirm",
    ]:
        with alice.fetch(
            "/rpc",
            json.dumps(
                {"jsonrpc": "2.0", "method": method, "id": 1, "params": ctx}
            ).encode(),
            {"content-type": "application/json"},
        ) as response:
            assert json.load(response)["error"]["data"]["code"] == "permission_denied"
    grant = admin.call(
        "service.grant", **ctx, source="site", role="requester", subject="alice"
    )
    client = External(admin.origin, ctx, grant["token"])
    with client.stream("events", request_id=rid, cursor=waiting["cursor"]) as stream:
        admin.call("service.revoke", **ctx, grant_id=grant["grant_id"])
        assert stream.read() == b""
    rejected(lambda: client.stream("events", request_id=rid))
    with ExitStack() as stack:
        for _ in range(64):
            stack.enter_context(
                alice.stream("events", request_id=rid, cursor=waiting["cursor"])
            )
        try:
            alice.stream("events", request_id=rid)
        except HTTPError as error:
            assert error.code == 429
        else:
            raise AssertionError("stream limit was not enforced")
        assert alice.rpc("get", request_id=rid)["status"] == "waiting_interaction"
        prompt = waiting["interaction"]
        answer = {
            "request_id": rid,
            "command_id": uid(),
            "interaction_id": prompt["interaction_id"],
            "revision": prompt["revision"],
            "action": "confirm",
            "answer": {"note": "Checked"},
        }
        assert reviewer.rpc("respond", **answer) == reviewer.rpc("respond", **answer)
        assert wait(alice, rid, ["completed"])["result"]["confirmed"]
        rejected(lambda: reviewer.rpc("respond", **{**answer, "command_id": uid()}))
    query = urlencode({**ctx, "request_id": rid, "cursor": 0})
    import time

    time.sleep(0.6)
    with alice.fetch(
        "/service/events?" + query, headers={"Last-Event-ID": str(waiting["cursor"])}
    ) as stream:
        events = [json.loads(line[5:]) for line in stream if line.startswith(b"data:")]
    assert (
        events[0]["seq"] == waiting["cursor"] + 1
        and events[-1]["type"] == "request.completed"
    )
    assert sum(e["type"] == "interaction.resolved" for e in events) == 1
    write(out, "replay.json", events)
    print(
        "PASS stale and foreign grants, active revocation, 64 streams, 429, decision replay and Last-Event-ID"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--host", type=Path, default=ROOT / "target/release/devdesk-host"
    )
    parser.add_argument(
        "--register", type=Path, default=ROOT / "target/web/intake-service.zip"
    )
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as t:
        proc, origin = start(
            args.host.resolve(), Path(t) / "data", None, args.out.resolve()
        )
        try:
            run(Client(origin), args.register, args.out)
        finally:
            stop(proc)
