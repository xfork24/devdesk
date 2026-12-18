#!/usr/bin/env python3
"""Control-plane identity matrix on a disposable dataset and synthetic credentials."""
import http.client
import json
import os
from pathlib import Path
import secrets
import socket
import stat
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4


def check_human_gate(rpc, operator, client):
    def read(method, parameters):
        code, reply = rpc(method, operator, parameters)
        assert code == 200 and "result" in reply, reply
        return reply["result"]

    def command(method, project=None, target=None, revision=None, **payload):
        parameters = {"command_id": str(uuid4()), "target": target,
                      "expected_revision": revision, "payload": payload}
        if project is not None:
            parameters["project_id"] = project
        return read(method, parameters)

    project = command("project.create", title="Runtime trust human gate")["id"]
    draft = command("workflow.create", project, name="Operator signature fixture", document={
        "schema_version": 6, "stages": [{"key": "gate", "name": "Gate"}],
        "steps": [{"key": "confirm", "name": "Confirm", "stage": "gate",
                   "executor": {"type": "control"}, "confirmation": "human"}],
    })
    workflow = command("workflow.publish", project, draft["id"], draft["revision"])
    run = command("workflow.start", project, project, 1,
                  workflow_ref=workflow["id"], role_agent_bindings={}, orchestration={"mode": "manual"})["id"]
    key = {"id": run, "project_id": project, "view": "status"}
    current = read("query.workflow_instance", key)
    plan = current["runtime"]["active_plan_revision_id"]
    command("workflow.step.dispatch", project, run, current["record"]["revision"],
            plan_revision_id=plan, step="confirm", execution_id=current["runtime"]["steps"][0]["id"])
    current = read("query.workflow_instance", key)
    step = current["runtime"]["steps"][0]
    assert step["status"] == "waiting_confirmation", step
    pending = command("workflow.decision.request", project, run, current["record"]["revision"],
                      plan_revision_id=plan, operation="workflow.step.confirm", reason="Review exact result",
                      arguments={"instance_id": run, "plan_revision_id": plan, "execution_id": step["id"],
                                 "step": "confirm", "input_digest": step["input_digest"], "outputs": step["outputs"]},
                      interaction={"title": "Review", "background": "Actual control result",
                                   "requested_action": "Confirm", "completed_work": "Dispatched control",
                                   "review_summary": "Synthetic acceptance data", "materials": [],
                                   "evidence": [{"label": "Execution", "purpose": "Inspect",
                                                 "instance_id": run, "execution_id": step["id"]}]})
    query = {"root_instance_id": run, "project_id": project}

    def decision():
        return next(row for row in read("query.orchestration", query)["decisions"] if row["id"] == pending["id"])

    original = decision()
    reason = "Accepted the exact fixture result"
    sign = {"command_id": str(uuid4()), "target": pending["id"], "project_id": project,
            "expected_revision": original["revision"], "payload": {"approved": True, "reason": reason}}
    status, refused = rpc("workflow.decision.resolve", client, sign)
    assert status == 200 and refused["error"]["data"]["code"] == "permission_denied", refused
    status, refused = rpc("workflow.decision.resolve", operator, sign, domain_bridge="invalid-lease")
    assert status == 200 and refused["error"]["data"]["code"] == "permission_denied", refused
    assert decision() == original
    signed = read("workflow.decision.resolve", sign)
    assert signed["status"] == "approved" and read("workflow.decision.resolve", sign) == signed
    sealed = decision()
    assert sealed["data"]["decision_ref"] == signed["decision_ref"] and sealed["signed_reason"] == reason
    print("PASS exact human gate: read-only and frame rejection, operator approval, replay and receipt", flush=True)


def main(binary, web):
    with tempfile.TemporaryDirectory(prefix="devdesk-runtime-trust-") as temporary:
        root = Path(temporary).resolve()
        keyfile = root / "private" / "bootstrap"
        dataset = root / "dataset"
        client_key = secrets.token_hex(32)
        env = dict(os.environ)
        env.pop("DEVDESK_ACCESS_TOKEN", None)
        env.update(DEVDESK_OPERATOR_ID="fixture-operator", DEVDESK_CLIENT_ACCESS_TOKEN=client_key)
        with socket.socket() as opened:
            opened.bind(("127.0.0.1", 0))
            port = opened.getsockname()[1]
        origin = f"http://127.0.0.1:{port}"

        def start(*selection):
            process = subprocess.Popen(
                [binary, "--port", str(port), "--bootstrap-file", str(keyfile), "--web-dir", web, *selection],
                cwd=root, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            )
            process.stdout.readline()
            actual = process.stdout.readline().strip()
            assert actual == origin, process.stderr.read()
            return process

        def request(path, data=None, *, cookie=None, method=None, extra=None):
            connection = http.client.HTTPConnection(urlsplit(origin).netloc, timeout=4)
            headers = {"Content-Type": "application/json", **(extra or {})}
            if cookie:
                headers["Cookie"] = cookie
            try:
                connection.request(method or ("POST" if data is not None else "GET"),
                                   path, None if data is None else json.dumps(data), headers)
                response = connection.getresponse()
                return response.status, dict(response.getheaders()), response.read()
            finally:
                connection.close()

        def login(value, previous=None):
            status, heads, _ = request("/session", {"access_token": value}, cookie=previous)
            assert status == 200, status
            header = heads["set-cookie"]
            assert value not in header and "HttpOnly" in header and "SameSite=Strict" in header
            return header.split(";", 1)[0]

        def rpc(method, cookie, params=None, **metadata):
            status, _, body = request("/rpc", {
                "jsonrpc": "2.0", "id": 1, "method": method, "params": params or {}, **metadata,
            }, cookie=cookie)
            return status, json.loads(body) if status == 200 else {}

        def lifecycle(cookie):
            state = json.loads(request("/capabilities", cookie=cookie)[2])["lifecycle"]
            return {"command_id": str(uuid4()), "instance_id": state["instance_id"],
                    "expected_revision": state["revision"]}

        process = start("--setup")
        try:
            page = request("/")
            assert page[0] == 200 and "set-cookie" not in page[1]
            assert "connect-src 'self';" in page[1]["content-security-policy"]
            probe_frame = request("/connection-probe.html")
            assert "sandbox allow-scripts" in probe_frame[1]["content-security-policy"]
            assert request("/session", {})[0] == 401
            assert request("/setup", {"path": str(dataset)})[0] == 401 and not dataset.exists()
            assert request("/shutdown", {})[0] == 401
            assert request("/capabilities")[0] == 401
            forged = rpc("query.workspace", None, operator_confirmed=True)
            assert forged[0] == 401
            assert request("/session", {"access_token": client_key}, extra={"Origin": "null"})[0] == 403

            if os.name != "nt":
                assert stat.S_IMODE(keyfile.stat().st_mode) == 0o600
                assert stat.S_IMODE(keyfile.parent.stat().st_mode) == 0o700
            operator_key = keyfile.read_text()
            first = login(operator_key)
            operator = login(operator_key)
            assert first != operator
            client = login(client_key)
            assert request("/setup", {"path": str(dataset)}, cookie=client)[0] == 403
            status, _, opened = request("/setup", {**lifecycle(operator), "path": str(dataset)}, cookie=operator)
            assert status == 200 and json.loads(opened)["root"] == str(dataset)
            assert request("/shutdown", lifecycle(operator), cookie=client)[0] == 403
            assert rpc("query.workspace", client)[1]["result"]["projects"] == []
            mutations = [
                "settings.update", "credentials.configure", "project.configuration.update",
                "workflow.step.approve", "workflow.step.confirm", "workflow.decision.resolve",
            ]
            for method in mutations:
                status, denied = rpc(method, client, operator_confirmed=True)
                assert status == 200 and denied["error"]["data"]["code"] == "permission_denied", denied
                status, admitted = rpc(method, operator)
                assert status == 200 and admitted["error"]["data"]["code"] != "permission_denied", admitted
            status, refused = rpc("workflow.step.approve", operator, domain_bridge="invalid-lease")
            assert status == 200 and refused["error"]["data"]["code"] == "permission_denied"
            settings = rpc("query.settings", operator)[1]["result"]
            payload = {"default_harness": "dsh"}
            cmd = {"command_id": str(uuid4()), "payload": payload,
                   "preconditions": [v for v in settings["versions"] if v["resource"]["id"] in payload]}
            assert "result" in rpc("settings.update", operator, cmd)[1]
            assert "result" in rpc("settings.update", operator, cmd)[1]
            assert rpc("query.workspace", client)[1]["result"]["default_harness"] == "dsh"
            check_human_gate(rpc, operator, client)

            for index in range(7):
                # Forwarded headers are untrusted, including those from the
                # caller's immediate proxy address.
                assert request("/session", {"access_token": "bad"},
                               extra={"X-Forwarded-For": f"192.0.2.{index + 1}"})[0] == 401
            status, headers, _ = request("/session", {"access_token": "bad"})
            assert status == 429 and headers["retry-after"] == "60"
            assert request("/session", method="DELETE", cookie=first)[0] == 204
            assert request("/capabilities", cookie=first)[0] == 401
            assert request("/capabilities", cookie=operator)[0] == 200
            fresh = login(operator_key, operator)
            assert request("/capabilities", cookie=operator)[0] == 401
            assert request("/shutdown", lifecycle(fresh), cookie=fresh)[0] == 200
            assert process.wait(timeout=15) == 0
        finally:
            if process.poll() is None:
                process.terminate()
            _, log = process.communicate(timeout=10)
            assert client_key not in log
            if keyfile.exists():
                assert keyfile.read_text() not in log

        process = start("--data", str(dataset))
        try:
            assert request("/capabilities", cookie=fresh)[0] == 401
            assert request("/capabilities", cookie=client)[0] == 401
            assert keyfile.read_text() == operator_key
            operator = login(operator_key)
            assert rpc("query.workspace", operator)[1]["result"]["default_harness"] == "dsh"
            assert request("/shutdown", lifecycle(operator), cookie=operator)[0] == 200
            assert process.wait(timeout=15) == 0
        finally:
            if process.poll() is None:
                process.terminate()
            process.communicate(timeout=10)
    print("PASS runtime trust: setup, operator/read-only admission, CSP, expiry on restart, revocation, retry budgets and settings replay")


if __name__ == "__main__":
    main(*(str(Path(argument).resolve()) for argument in sys.argv[1:3]))
