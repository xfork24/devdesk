"""Collect public responses from a disposable, explicitly selected test Host."""

import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
from urllib.error import HTTPError, URLError
from urllib.request import build_opener, ProxyHandler
from uuid import uuid4

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "performance"))
from workbench_release import Client, start, stop


def response_from(opener, path):
    try:
        response = opener(path)
    except HTTPError as error:
        with error:
            return {"status": error.code}
    with response:
        return {"status": response.status, "body": json.load(response)}


def policy_responses(client):
    def rpc(method, **params):
        with client.request("/rpc", {
            "id": 1, "jsonrpc": "2.0", "method": method, "params": params,
        }) as response:
            return json.load(response)

    query = "query.workflow_improvement"
    configure = "workflow.improvement.configure"
    project = client.call("project.create", command_id=str(uuid4()),
                          payload={"title": "Independent capability catalog fixture"})
    project_id = project["id"]
    # The policy is persisted and read back without scheduling improvements.
    command = {
        "target": project_id, "expected_revision": 0,
        "payload": {
            "enabled": False,
            "baseline_ref": "builtin-devdesk-workflow-smoke:1",
            "proposer_ref": "builtin-devdesk-agent-administrator:3",
            "max_attempts": 1,
        },
    }
    return {
        "empty": rpc(query, project_id=project_id),
        "configured": rpc(configure, project_id=project_id, command_id=str(uuid4()), **command),
        "readback": rpc(query, project_id=project_id),
        "stale": rpc(configure, project_id=project_id, command_id=str(uuid4()), **command),
        "afterStale": rpc(query, project_id=project_id),
        "unscopedRead": rpc(query),
        "unscopedWrite": rpc(configure, command_id=str(uuid4()), **command),
    }


def capture(binary):
    with tempfile.TemporaryDirectory(prefix="devdesk-independent-capabilities-") as temp:
        directory = Path(temp)
        os.environ["HOME"] = temp
        process, origin = start(binary, directory / "data", None, directory)
        try:
            client = Client(origin, timeout=5)
            anonymous = build_opener(ProxyHandler({}))
            paths = {
                "detail": "/capabilities?detail=1",
                "default": "/capabilities",
                "zero": "/capabilities?detail=0",
            }
            http = {name: response_from(client.request, path) for name, path in paths.items()}
            denied = {name: response_from(
                lambda route: anonymous.open(origin + route, timeout=5), path,
            ) for name, path in paths.items()}
            cli = {
                name: json.loads(subprocess.check_output(
                    [binary, "capabilities", option], cwd=directory, timeout=10,
                ))
                for name, option in {"detail": "--describe", "light": "--print"}.items()
            }
            try:
                policy = policy_responses(client)
            except (RuntimeError, URLError, TimeoutError, ValueError, KeyError) as error:
                # Keep a policy fixture error from masking successful catalog collection.
                policy = {"fixtureError": f"Policy fixture failed: {type(error).__name__}"}
            return {"http": http, "anonymous": denied, "cli": cli, "policy": policy}
        finally:
            stop(process)


def terminate(_signal, _frame):
    raise SystemExit("Host collection timed out")


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, terminate)
    print(json.dumps(capture(Path(sys.argv[1]).resolve(strict=True))))
