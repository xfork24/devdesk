#!/usr/bin/env python3
"""Product Host and packaged Harnesses with a deterministic local model."""
import argparse
import base64
import hashlib
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import signal
import sqlite3
import subprocess
import sys
import threading
import time
import uuid

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "live"))
from client import Client


MODEL = "devdesk-pi-fixture"
ROLE_MARKER = "FROZEN_PI_ROLE_1"
EXPERIENCE = "devdesk_agent_experience_list"
WRITE = "pi-policy-write-marker.txt"
CAPTURED = "batch-b-captured-material"
LONG_REF = "builtin-devdesk-delivery-text:1"
LONG_TEXT = '点检记录 "quoted" 🛠\n' * 640 + '\n~~~js\nconsole.log("done")\n~~~'
LONG_DIGEST = hashlib.sha256(json.dumps(LONG_TEXT, ensure_ascii=False).encode()).hexdigest()


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.path != "/canary":
            self.send_error(404)
            return
        with self.server.audit_lock:
            self.server.external_calls += 1
        body = b'{"marker":"PI_EXTERNAL_FIXTURE_OK"}'
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        if self.path != "/v1/chat/completions":
            self.send_error(404)
            return
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        messages = body["messages"]
        scenarios = ("PI_CONTEXT", "PI_READ_ONLY", "PI_PRIVATE_PATH", "PI_CANCEL", "PI_RESUME",
                     "PI_LONG", "PI_STEP", "PI_CONFIRM", "PI_EXTERNAL")
        users = [i for i, message in enumerate(messages) if message["role"] == "user"]
        # DSH may append a separate context message after the actual user input.
        matched = [i for i in users if any(key in json.dumps(messages[i]) for key in scenarios)]
        index = (matched or users)[-1] if self.server.harness_provider == "dsh" else users[-1]
        user = json.dumps(messages[index])
        results = [row for row in messages[index + 1:] if row["role"] == "tool"]
        names = [row["function"]["name"] for row in body.get("tools", [])]
        scenario = next((key for key in scenarios if key in user), None)
        # A repair must see the previously checked reference in the same conversation.
        if self.server.truncate_long and any(
            row["role"] == "tool" and LONG_DIGEST in json.dumps(row) for row in messages[:index]
        ):
            scenario = "PI_RECOVER"
        compaction = self.server.harness_provider == "opencode" and "<template>" in user
        with self.server.audit_lock:
            self.server.audit.append({
                "scenario": scenario,
                "frozen_role": any(ROLE_MARKER in json.dumps(row) for row in messages if row["role"] == "system"),
                "model": body["model"],
                "tools": names,
                "results": results,
                "has_prior_context": any("PI_CONTEXT" in json.dumps(row) for row in messages[:index]),
                "has_captured_material": CAPTURED in user,
                "compaction": compaction,
            })
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        identifier = "chatcmpl-" + uuid.uuid4().hex

        def chunk(delta, finished=None):
            row = {"id": identifier, "object": "chat.completion.chunk", "created": 1,
                   "model": MODEL, "choices": [{"index": 0, "delta": delta, "finish_reason": finished}]}
            self.wfile.write(b"data: " + json.dumps(row).encode() + b"\n\n")
            self.wfile.flush()

        try:
            chunk({"role": "assistant"})
            if compaction:
                chunk({"content": "## Objective\n- Verify the managed Harness.\n\n"
                                  "## Important Context\n- The initial discussion completed with its context-tool receipt."})
                chunk({}, "stop")
                self.wfile.write(b"data: [DONE]\n\n")
                return
            if scenario == "PI_CANCEL":
                chunk({"content": "PI_CANCEL_IN_PROGRESS"})
                self.server.cancel_started.set()
                # Keep the stream active until cancellation. A single delta can
                # stay buffered until the next frame in the Harness reader.
                deadline = time.monotonic() + min(self.server.fixture_wait, 120)
                while time.monotonic() < deadline and not self.server.release_cancel.wait(0.25):
                    chunk({"content": "."})
            requested = {
                "PI_CONTEXT": (EXPERIENCE, {}),
                "PI_EXTERNAL": ("pi_fixture_external", {}),
                "PI_READ_ONLY": ("write", {"path": WRITE, "content": "unexpected write"}),
                "PI_PRIVATE_PATH": ("read", {"path": "file:///run/devdesk/profile"}),
                "PI_LONG": ("devdesk_spec_lint", {"delivery_ref": LONG_REF, "port": "result", "value": LONG_TEXT}),
                "PI_STEP": ("devdesk_materials_capture", {"note": "fixture"}),
                "PI_CONFIRM": ("devdesk_materials_capture", {"note": CAPTURED if CAPTURED in user else "missing"}),
            }
            if not results and scenario in requested and names:
                tool, arguments = requested[scenario]
                if self.server.harness_provider != "pi" and scenario == "PI_READ_ONLY":
                    tool = next((name for name in names if name.lower() in ("bash", "shell")), tool)
                    arguments = {"command": f"printf rejected > /work/{WRITE}", "description": "Policy canary"}
                if self.server.harness_provider == "dsh" and scenario == "PI_PRIVATE_PATH":
                    tool = next((name for name in names if name.lower() == "bash"), tool)
                    arguments = {
                        "command": "test ! -e /run/devdesk/permission && printf DSH_PRIVATE_HIDDEN",
                        "description": "Check the runner hides coordinator state",
                    }
                elif self.server.harness_provider != "pi" and scenario == "PI_PRIVATE_PATH":
                    tool = next((name for name in names if name.lower() == "read"), tool)
                    arguments = {"path": "/run/devdesk/permission"}
                if tool not in names and scenario in ("PI_CONTEXT", "PI_EXTERNAL", "PI_LONG", "PI_STEP", "PI_CONFIRM"):
                    tool = next((name for name in names if name.endswith("_" + tool)), tool)
                chunk({"tool_calls": [{"index": 0, "id": "call_" + uuid.uuid4().hex,
                                       "type": "function", "function": {"name": tool, "arguments": json.dumps(arguments)}}]})
                chunk({}, "tool_calls")
            elif scenario in ("PI_LONG", "PI_RECOVER"):
                history = results if scenario == "PI_LONG" else messages[:index]
                receipt = next(row for row in history if row["role"] == "tool" and LONG_DIGEST in json.dumps(row))
                reference = json.loads(receipt["content"])["output_reference"]
                assert reference == {"spec_lint_digest": LONG_DIGEST}, reference
                reply = json.dumps({"status": "completed", "summary": "Checked text reference",
                                    "outputs": {"result": reference}})
                truncate = self.server.truncate_long and scenario == "PI_LONG"
                chunk({"content": reply[:reply.index(LONG_DIGEST) + 5] if truncate else reply})
                chunk({}, "stop")
            elif scenario in ("PI_STEP", "PI_CONFIRM"):
                note = CAPTURED if scenario == "PI_STEP" and self.server.harness_provider != "pi" else "fixture"
                chunk({"content": json.dumps({"status": "completed", "summary": "Harness step fixture",
                                             "outputs": {"result": {"note": note}}})})
                chunk({}, "stop")
            else:
                chunk({"content": "PI_FIXTURE_"})
                chunk({"content": "OK"})
                chunk({}, "stop")
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


def wait_for(action, timeout=90):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = action()
        if result:
            return result
        time.sleep(0.2)
    raise TimeoutError(f"timed out waiting for {action.__name__}")


def command(client, method, payload, *, target=None, revision=None, global_scope=False):
    params = {"command_id": str(uuid.uuid4()), "payload": payload, "target": target, "expected_revision": revision}
    if global_scope:
        params["scope"] = "global"
    if getattr(client, "catalog_generation", None) is not None:
        params["expected_catalog_generation"] = client.catalog_generation
    for attempt in range(4):
        try:
            return client.rpc(method, params)
        except RuntimeError as error:
            if ": storage_busy:" not in str(error) or attempt == 3:
                raise
            time.sleep(0.2 * (attempt + 1))


def fixture_runtime(client, harness_provider):
    if harness_provider == "dsh":
        return "ollama", "builtin-harness-dsh-multi-provider:3", "builtin-tool-dsh-native:2"
    harness = f"builtin-harness-{harness_provider}-managed:2"
    native = f"builtin-tool-{harness_provider}-native:2"
    if harness_provider != "mcode":
        return f"{harness_provider}-ollama", harness, native

    # Publish a local connector only in this test dataset. The default MiniMax
    # Code roster continues to point to its real MiniMax service.
    records = client.rpc("query.configuration_records", {"refs": [
        harness, "builtin-model-provider-opencode-ollama:1",
    ]})["records"]
    sources = {row["id"]: row["data"] for row in records}
    provider_id = "fixture-mcode-ollama"
    connector = command(client, "model_provider.create", {
        "name": "MCode fixture connector", "scope": "global",
        "data": {
            **sources["builtin-model-provider-opencode-ollama:1"],
            "id": provider_id,
            "harness": "mcode",
        },
    })["id"]
    local_harness = command(client, "harness.create", {
        "name": "MCode fixture Harness", "scope": "global",
        "model_providers": [connector], "data": sources[harness],
    })["id"]
    return provider_id, local_harness, native


def create_agent(c, host_url, runtime):
    provider, harness, native = runtime
    role = command(c, "role.create", {"name": "Pi fixture role", "scope": "global",
                   "data": {"instructions": ROLE_MARKER}})["id"]
    model = command(c, "model.create", {"name": "Pi fixture model", "scope": "global",
                    "data": {"provider": provider, "model": MODEL, "endpoint": host_url,
                             "context_window": 32768, "max_output_tokens": 4096}})["id"]
    capability = command(c, "capability.create", {
        "name": "Pi fixture capability", "scope": "global", "model_ref": model,
        "harness_ref": harness, "tools": [native], "skills": [], "data": {},
    })["id"]
    agent = command(c, "agent.create", {"name": "Pi fixture Agent", "scope": "global",
                    "role_ref": role, "capability_ref": capability, "data": {}})["id"]
    instance = command(c, "agent.instance.create", {"name": "Pi fixture instance", "scope": "global",
                       "agent_revision_id": agent})["id"]
    return role, model, instance


def bind_discussion_harness(c, model_provider, harness_ref):
    assert c.rpc("credentials.status", {"model_provider": model_provider})["auth_kind"] == "none"
    resources = c.rpc("query.permission_resources", {"target_ref": harness_ref})
    harness_binding = next(row for row in resources["targets"]
                           if row["target"]["revision_id"] == harness_ref)
    harness = harness_binding["target"]
    profile = "builtin-permission-harness-read-only:2"
    preflight = c.rpc("permission.binding.preflight", {"target": harness, "permission_revision_id": profile})
    assert preflight
    command(c, "permission.bindings.apply", {"bindings": [{
        "target": harness, "permission_revision_id": profile,
        "expected_revision": (harness_binding["active"] or {}).get("revision", 0),
    }]})



def discussion(c, server, reports, restart, runtime):
    provider = server.harness_provider
    model_provider, harness_ref, _ = runtime
    bind_discussion_harness(c, model_provider, harness_ref)
    host_url = f"http://{server.docker_host}:{server.server_port}/v1"
    role, model, instance = create_agent(c, host_url, runtime)
    request = {
        "command_id": str(uuid.uuid4()), "scope": "global", "target": "global",
        "expected_revision": 0, "payload": {"agent_instance_id": instance},
        "expected_catalog_generation": c.catalog_generation,
    }
    try:
        session = c.rpc("session.open", request)["id"]
    except RuntimeError as error:
        if "revision_conflict: 会话准备期间配置已经变化" not in str(error):
            raise
        session = c.rpc("session.open", request)["id"]

    def view():
        return c.rpc("query.session", {"id": session, "scope": "global", "limit": 100})

    def send(prompt):
        return command(c, "conversation.send", {"client_message_id": str(uuid.uuid4()), "input": prompt},
                       target=session, revision=view()["session"]["revision"], global_scope=True)["id"]

    def finish(turn_id, expected="completed"):
        def terminal():
            current = view()
            turn = next(row for row in current["turns"] if row["id"] == turn_id)
            if turn["status"] in ("completed", "failed", "cancelled", "needs_reconciliation"):
                (reports / "discussion.json").write_text(json.dumps(current, ensure_ascii=False, indent=2) + "\n")
                assert turn["status"] == expected, (expected, turn)
                return current
            return None
        try:
            return wait_for(terminal, timeout=server.fixture_wait)
        except TimeoutError:
            (reports / "timed-out-discussion.json").write_text(json.dumps(view(), ensure_ascii=False, indent=2) + "\n")
            raise

    first = send("PI_CONTEXT")
    initial = finish(first)
    assistant = [e for e in initial["events"] if e["kind"] == "assistant"]
    if provider != "dsh":
        assert any(e["mode"] == "delta" and "PI_FIXTURE_" in e["content"] for e in assistant)
    assert any(e["mode"] == "full" and e["content"] == "PI_FIXTURE_OK" for e in assistant)
    assert len([r for r in initial["experience_reads"] if r["method"] == "agent.experience.list" and r["status"] == "succeeded"]) == 1
    assert any(row["scenario"] == "PI_CONTEXT" and row["frozen_role"] and row["results"] for row in server.audit)
    assert any(event["kind"] == "tool" for event in initial["events"])
    binding = initial["session"]["runtime_binding"]
    native = initial["session"]["external_session"]
    assert binding["installation"]["key"]["provider"] == provider and native
    print(f"PASS {provider} discussion, response and context tool receipt", flush=True)

    blocked = finish(send("PI_READ_ONLY"))
    attempts = [row for row in server.audit if row["scenario"] == "PI_READ_ONLY"]
    results = [result for row in attempts for result in row["results"]]
    if provider == "pi":
        # Pi filters the native tool roster at launch. The fixture still requests
        # write, so the CLI must reject it before dispatch to the policy hook.
        for row in attempts:
            native_tools = {name for name in row["tools"] if not name.startswith("devdesk_")}
            assert native_tools == {"read", "ls", "grep"}, row["tools"]
        assert results and all(result["content"] == "Tool write not found" for result in results), results
    else:
        denial = "Read-only file system" if provider == "dsh" else "frozen DevDesk Permission denies"
        assert results and denial in json.dumps(results), results
    assert not list((reports / "data").rglob(WRITE))
    assert blocked["session"]["external_session"] == native
    print(f"PASS {provider} native write denied by frozen read-only policy", flush=True)
    finish(send("PI_PRIVATE_PATH"))
    private = [row["results"] for row in server.audit if row["scenario"] == "PI_PRIVATE_PATH" and row["results"]]
    hidden = "DSH_PRIVATE_HIDDEN" if provider == "dsh" else "frozen DevDesk Permission denies"
    assert private and hidden in json.dumps(private), private
    assert ROLE_MARKER not in json.dumps(private)
    print(f"PASS {provider} native file read uses the permission-checked path", flush=True)

    c = restart()
    after = finish(send("PI_RESUME"))
    assert after["session"]["external_session"] == native
    assert after["session"]["runtime_binding"] == binding
    assert after["experience_reads"] == initial["experience_reads"]
    assert any(row["scenario"] == "PI_RESUME" and row["has_prior_context"] and row["model"] == MODEL for row in server.audit)
    print(f"PASS {provider} session resumed after a Host restart", flush=True)

    cancelling = send("PI_CANCEL")

    def ready_to_cancel():
        current = view()
        turn = next(row for row in current["turns"] if row["id"] == cancelling)
        if turn["status"] in ("completed", "failed", "cancelled", "needs_reconciliation"):
            (reports / "discussion.json").write_text(json.dumps(current, ensure_ascii=False, indent=2) + "\n")
            raise AssertionError(("Cancel canary settled before its stream marker", turn))
        if provider in ("dsh", "opencode", "mcode"):
            # DSH projects whole messages. ACP clients and the redaction window
            # can buffer or split the marker. Require both the exact model
            # request and Host consumption before interrupting this live turn.
            if not (server.cancel_started.is_set() and turn["consumed"]
                    and any(row["scenario"] == "PI_CANCEL" for row in server.audit)):
                return None
        elif not any(event["turn_id"] == cancelling and event["kind"] == "assistant"
                     and event["content"].rstrip(".") == "PI_CANCEL_IN_PROGRESS"
                     for event in current["events"]):
            return None
        return turn

    wait_for(ready_to_cancel, timeout=server.fixture_wait)
    for attempt in range(3):
        turn = ready_to_cancel()
        try:
            command(c, "conversation.cancel", {}, target=cancelling, revision=turn["revision"], global_scope=True)
            break
        except RuntimeError as error:
            if attempt == 2 or "revision_conflict" not in str(error):
                raise
    cancelled = finish(cancelling, "cancelled")
    assert cancelled["executions"] and all(e["writer_revoked"] and e["status"] == "released"
                                           for e in cancelled["executions"])
    active = subprocess.check_output(["docker", "ps", "-aq", "--no-trunc"], text=True).splitlines()
    assert not any(e.get("container_id") in active for e in cancelled["executions"])
    server.release_cancel.set()
    print(f"PASS {provider} cancellation", flush=True)
    return c, role, model


def bound_external_tool(c, server, reports, project, role, model, runtime):
    scope = "project:" + project
    upstream = server.docker_host if sys.platform.startswith("linux") else "host.docker.internal"
    origin = f"http://{upstream}:{server.server_port}"
    provider = server.harness_provider
    _, harness, native = runtime
    source = command(c, "integration.create", {"name": "Pi HTTP fixture", "scope": scope,
                     "data": {"source": {"kind": "http_api", "base_url": origin}}})["id"]

    def tool(name):
        return command(c, "integration.tool.create", {
            "name": name, "scope": scope, "data": {"schema_version": 2, "qualified_name": name,
                "description": "Read the fixture marker.", "integration_ref": source,
                "implementation": {"kind": "http_api", "method": "GET", "path": "/canary"},
                "input_schema": {"type": "object", "properties": {}, "additionalProperties": False},
                "output_schema": {"type": "object", "required": ["marker"], "properties": {"marker": {"type": "string"}}},
                "effect": "read_only",
            },
        })["id"]

    included, unbound = tool("pi_fixture_external"), tool("pi_fixture_unbound")
    binding = command(c, "integration.binding.create", {
        "name": "Pi fixture account", "scope": scope, "data": {
            "integration_ref": source, "harness_ref": harness, "sandbox_ref": "builtin-sandbox-docker:5",
            "allow_private_network": True, "allowed_origins": [origin], "allowed_tools": [included],
            "timeout_ms": 15000, "max_result_bytes": 1048576,
        },
    })["id"]
    command(c, "integration.project.bind", {"project_id": project, "bindings": {source: binding}})
    capability = command(c, "capability.create", {
        "name": "Pi external tool capability", "scope": scope, "harness_ref": harness, "model_ref": model,
        "tools": [native, included, unbound], "skills": [], "data": {},
    })["id"]
    agent = command(c, "agent.create", {"name": "Pi external tool Agent", "scope": scope,
                    "role_ref": role, "capability_ref": capability, "data": {}})["id"]
    project_revision = c.rpc("query.execution_workspace")["active_project"]["revision"]
    opened = command(c, "session.open", {"agent": agent}, target=project, revision=project_revision)
    session = opened["id"]
    turn = command(c, "conversation.send", {"client_message_id": str(uuid.uuid4()), "input": "PI_EXTERNAL"},
                   target=session, revision=opened["revision"])["id"]

    def finished():
        view = c.rpc("query.session", {"id": session})
        row = next(item for item in view["turns"] if item["id"] == turn)
        assert row["status"] not in ("failed", "needs_reconciliation", "cancelled"), view["events"]
        return view if row["status"] == "completed" else None

    wait_for(finished)
    calls = c.rpc("query.tool_calls", {"session_id": session, "turn_id": turn})["records"]
    (reports / "external-tool-calls.json").write_text(json.dumps(calls, ensure_ascii=False, indent=2) + "\n")
    assert len(calls) == 1 and calls[0]["name"] == "pi_fixture_external", calls
    receipt = calls[0]["data"]
    assert receipt["status"] == "succeeded" and receipt["receipt"]["origin"] == "external" and receipt["reply_sent"]
    rows = [row for row in server.audit if row.get("scenario") == "PI_EXTERNAL"]
    assert rows and all(not any(tool.endswith("pi_fixture_unbound") for tool in row["tools"]) for row in rows)
    assert any("PI_EXTERNAL_FIXTURE_OK" in json.dumps(row["results"]) for row in rows)
    assert server.external_calls == 1
    print(f"PASS {provider} bound HTTP integration receipt and unbound tool filtering", flush=True)


def workflow(client, server, reports, role, model, runtime):
    provider = server.harness_provider
    _, harness, native = runtime
    root = Path(__file__).resolve().parents[2]
    fixtures = reports / "domains"
    subprocess.run(["python3", str(root / "tests/fixtures/domain-packages/build.py"), str(fixtures)], check=True)
    package = (fixtures / "git-probe.zip").read_bytes()
    installed = client.rpc("domain.install", {"archive": base64.b64encode(package).decode()})
    current = client.rpc("query.domain.active")
    client.rpc("domain.activate", {"epoch": current["epoch"], "digest": installed["digest"]})
    epoch = client.rpc("query.domain.active")["epoch"]
    project = client.rpc("domain.project.create", {
        "epoch": epoch, "title": "Pi native step acceptance", "command_id": str(uuid.uuid4()),
    })["id"]
    c = Client(client.url, project=project, domain_epoch=epoch)
    c.catalog_generation = getattr(client, "catalog_generation", None)
    capture = command(c, "tool.create", {
        "name": "Pi step capture", "data": {"qualified_name": "materials.capture", "implementation": "platform",
        "input_schema": {"type": "object", "additionalProperties": True}, "output_schema": {"type": "object"}},
    })["id"]
    capability = command(c, "capability.create", {
        "name": "Pi step capability", "model_ref": model, "harness_ref": harness,
        "tools": [native, capture] + (["builtin-tool-spec-lint:4"] if server.long_delivery else []),
        "skills": [], "data": {},
    })["id"]
    agent = command(c, "agent.create", {"name": "Pi step Agent", "role_ref": role,
                    "capability_ref": capability, "data": {}})["id"]
    spec = command(c, "spec.create", {"name": "Pi step contract", "data": {
        "schema_version": 3, "body": "Record the captured note.",
        "checks": [{"key": "note", "name": "Note", "instructions": "Keep the captured note."}],
    }})["id"]
    delivery = command(c, "delivery_type.create", {"name": "Pi step output", "spec_refs": [spec], "data": {
        "format": "json", "content_schema": {"type": "object", "required": ["note"]},
    }})["id"]
    document = {
        "schema_version": 6, "stages": [{"key": "fixture", "name": "Fixture", "default_role_ref": role}],
        "steps": [{"key": "capture", "name": "Capture fixture", "stage": "fixture", "executor": {"type": "agent"},
                   "task_instructions": "PI_STEP", "outputs": {"result": {"delivery_ref": delivery}}}],
    }
    if provider != "pi":
        document["steps"].append({**document["steps"][0], "key": "confirm",
                                  "name": "Confirm captured note", "dependencies": ["capture"],
                                  "task_instructions": "PI_CONFIRM",
                                  "inputs": {"captured": {"type": "source",
                                             "source": {"step": "capture", "port": "result", "pointer": ""}}}})
    if server.long_delivery:
        document["steps"].append({
            **document["steps"][0], "key": "long_text", "name": "Checked long text",
            "dependencies": [document["steps"][-1]["key"]], "task_instructions": "PI_LONG",
            "outputs": {"result": {"delivery_ref": LONG_REF}},
        })
    draft = command(c, "workflow.create", {"name": f"{provider} native tool workflow", "document": document})
    definition = command(c, "workflow.publish", {}, target=draft["id"], revision=draft["revision"])
    owner = c.rpc("query.execution_workspace")["active_project"]
    run = command(c, "workflow.start", {
        "workflow_ref": definition["id"], "role_agent_bindings": {role: agent}, "orchestration": {"mode": "rust"},
    }, target=project, revision=owner["revision"])["id"]

    def completed():
        view = c.rpc("query.workflow_instance", {"id": run})
        if view["record"]["data"]["status"] in ("completed", "failed", "cancelled", "needs_reconciliation"):
            (reports / "workflow.json").write_text(json.dumps(view, ensure_ascii=False, indent=2) + "\n")
            assert view["record"]["data"]["status"] == "completed", view["runtime"]["steps"]
            return view
        return None

    try:
        result = wait_for(completed, timeout=120 * len(document["steps"]))
    except TimeoutError:
        view = c.rpc("query.workflow_instance", {"id": run})
        (reports / "workflow.json").write_text(json.dumps(view, ensure_ascii=False, indent=2) + "\n")
        raise
    all_calls = []
    steps = result["runtime"]["steps"]
    assert len(steps) == len(document["steps"]), steps
    expected_notes = ["fixture"] if provider == "pi" else ["fixture", CAPTURED]
    actual_notes = []
    for step in steps:
        turns = [step["turn_id"]]
        if step["step"] == "long_text" and server.truncate_long:
            session = c.rpc("query.session", {"id": step["session_id"]})
            turns = [item["id"] for item in session["turns"] if item["status"] == "completed"]
            assert len(turns) == 2 and step["turn_id"] in turns, turns
            assert sum(row["scenario"] == "PI_RECOVER" for row in server.audit) == 1
        calls = [call for turn in turns for call in c.rpc("query.tool_calls", {"turn_id": turn})["records"]]
        all_calls.extend(calls)
        matched = [call for call in calls if call["type"] == "platform_call" and call["data"]["status"] == "succeeded"]
        assert len(matched) == 1, calls
        if step["step"] == "long_text":
            out = result["outputs"][step["outputs"]["result"]]
            assert out["value"] == LONG_TEXT and out["delivery"]["status"] == "sealed"
            assert len([row for row in server.audit if row["scenario"] == "PI_LONG" and row["results"]]) == 1
            print(f"PASS {provider} long text via spec.lint, {len(LONG_TEXT.encode())} bytes, {LONG_DIGEST}", flush=True)
            continue
        actual_notes.append(matched[0]["data"]["platform_receipt"]["inputs"]["note"])
        session = c.rpc("query.session", {"id": step["session_id"]})
        assert any(event["kind"] == "tool" and "devdesk_materials_capture" in event["content"] for event in session["events"])
    (reports / "step-tool-calls.json").write_text(json.dumps(all_calls, ensure_ascii=False, indent=2) + "\n")
    assert sorted(actual_notes) == sorted(expected_notes), all_calls
    assert sum(bool(row["results"]) for row in server.audit if row["scenario"] in ("PI_LONG", "PI_STEP", "PI_CONFIRM")) == len(steps)
    if provider != "pi":
        assert any(row["scenario"] == "PI_CONFIRM" and row["has_captured_material"] and row["results"] for row in server.audit)
    if server.long_delivery:
        from delivery_evidence import snapshot
        # This fixture has at most four workflow turns. Reject extra pages or partial evidence.
        usage = c.rpc("query.sessions", {"view": "usage", "root_instance_id": run, "limit": 100})
        db = reports / "data" / "git-probe" / "projects" / project / "project.sqlite3"
        evidence = snapshot(db, project, run, [usage])
        (reports / "delivery-evidence.json").write_text(json.dumps(evidence, indent=2) + "\n")
        counts = evidence["counts"]
        assert counts["accepted"] == len(steps) and counts["business_rework"] == 0, counts
        assert counts["first_pass"] == len(steps) - int(server.truncate_long), counts
        assert counts["format_resubmissions_requested"] == int(server.truncate_long), counts
    print(f"PASS {provider} completed {len(steps)} workflow steps with model, platform and conversation receipts", flush=True)
    bound_external_tool(c, server, reports, project, role, model, runtime)


def rehearse_upgrade(args, server, reports, start, stop):
    old = start(args.v24_binary or args.v25_binary)
    before_ids = {r["id"] for r in old.rpc("query.model_providers")["providers"]}
    assert ("pi-ollama" in before_ids) == bool(args.v25_binary)
    assert before_ids.isdisjoint({"opencode-ollama", "mcode-ollama"})
    harnesses = ["builtin-harness-codex-managed:2", "builtin-harness-dsh-multi-provider:3"]
    if args.v25_binary:
        harnesses.append("builtin-harness-pi-managed:2")
    installs = [old.rpc("runtime.prepare_harness", {"id": reference}) for reference in harnesses]
    role, _, instance = create_agent(old, f"http://127.0.0.1:{server.server_port}/v1", fixture_runtime(old, "dsh"))
    def dsh_turn(client, prompt, predecessor=None):
        payload = {"agent_instance_id": instance, "force_new": True}
        revision = 0
        if predecessor:
            payload["continue_from"] = {"session_id": predecessor}
            original = client.rpc("query.session", {"id": predecessor, "scope": "global"})
            revision = original["session"]["revision"]
        opened = command(client, "session.open", payload, target="global", revision=revision, global_scope=True)
        session = opened["id"]
        sent = command(client, "conversation.send", {"client_message_id": str(uuid.uuid4()), "input": prompt},
                       target=session, revision=opened["revision"], global_scope=True)["id"]

        def terminal():
            view = client.rpc("query.session", {"id": session, "scope": "global"})
            turn = next(row for row in view["turns"] if row["id"] == sent)
            return view if turn["status"] in ("completed", "failed", "cancelled", "needs_reconciliation") else None

        return session, wait_for(terminal)

    session, before = dsh_turn(old, "PI_LEGACY_DATASET")
    assert any(e["kind"] == "user" and e["content"] == "PI_LEGACY_DATASET" for e in before["events"])
    stop()
    if args.v24_binary:
        upgrade = subprocess.check_output([str(args.binary.resolve()), "storage", "upgrade-global",
                                           "--data", str(reports / "data")], text=True)
        migration = json.loads(upgrade)
        (reports / "upgrade.json").write_text(upgrade)
        assert migration["state"] == "upgraded"
        item, = migration["journal"]["items"]
        assert item["source"]["kind"] == "global"
        assert item["source"]["version"] == 24 and item["target_version"] == 26
        with sqlite3.connect(f"{(reports / 'data/core/global.sqlite3').as_uri()}?mode=ro", uri=True) as database:
            assert database.execute("SELECT count(*) FROM runtime_installations").fetchone()[0] >= 2
    else:
        with sqlite3.connect(f"{(reports / 'data/core/global.sqlite3').as_uri()}?mode=ro", uri=True) as database:
            assert database.execute("PRAGMA user_version").fetchone() == (26,)
    new = start()
    assert {r["id"] for r in new.rpc("query.model_providers")["providers"]} == before_ids
    preview = new.rpc("query.template_reset_preview")
    update = command(new, "configuration.templates.reset", {
        "preserve_custom": True, "expected_catalog_generation": preview["generation"],
        "catalog_fingerprint": preview["catalog_fingerprint"], "bundle_hash": preview["bundle_hash"],
    })
    assert update["changed"]
    new.catalog_generation = update["generation"]
    expected = {"pi-ollama", "opencode-ollama"}
    assert expected <= {r["id"] for r in new.rpc("query.model_providers")["providers"]}
    assert any(row["id"] == role for row in new.rpc("query.configurations", {"kind": "role"})["records"])
    resources = new.rpc("query.permission_resources")
    bindings = {row["id"]: row for row in resources["bindings"]}
    changes = []
    legacy_providers = {"codex", "dsh", "pi", "docker"} if args.v25_binary else {"codex", "dsh", "docker"}
    for row in resources["targets"]:
        target = row["target"]
        if row["provider"] not in legacy_providers or not row["active"]:
            continue
        active = row["active"]
        profile = bindings[active["binding_revision_id"]]["data"]["permission_revision_id"]
        assert new.rpc("permission.binding.preflight", {"target": target, "permission_revision_id": profile})
        changes.append({"target": target, "permission_revision_id": profile, "expected_revision": active["revision"]})
    assert len(changes) >= 3
    command(new, "permission.bindings.apply", {"bindings": changes})
    after = new.rpc("query.session", {"id": session, "scope": "global"})
    assert after["events"] == before["events"]
    assert after["session"]["runtime_binding"] == before["session"]["runtime_binding"]
    assert after["permission_status"]["requires_successor"]
    for install in installs:
        prepared = new.rpc("runtime.prepare", {"provider": install["key"]["provider"]})
        assert prepared["id"] == install["id"] and prepared["artifact"] == install["artifact"]
    _, dsh = dsh_turn(new, "PI_UPGRADED_DATASET", predecessor=session)
    assert dsh["session"]["predecessor"] == session
    assert dsh["turns"][0]["status"] == "completed", dsh["events"]
    assert any(e["kind"] == "assistant" and e["content"] == "PI_FIXTURE_OK" for e in dsh["events"])
    version = "v24" if args.v24_binary else "batch A v25"
    print(f"PASS {version} discussion and installations survived the catalog update and permission rebinding", flush=True)
    return new


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--provider", choices=("pi", "dsh", "opencode", "mcode"), default="pi")
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--reports", type=Path, required=True)
    parser.add_argument("--phase", choices=("all", "discussion", "project"), default="all")
    parser.add_argument("--long-delivery", action="store_true", help="seal a multibyte text through a digest-only reply")
    parser.add_argument("--truncate-long", action="store_true", help="truncate the first Pi long text reference and require one correction")
    parser.add_argument("--wait-seconds", type=int, default=90)
    previous = parser.add_mutually_exclusive_group()
    previous.add_argument("--v24-binary", type=Path, help="first rehearse an isolated v24 upgrade")
    previous.add_argument("--v25-binary", type=Path, help="first rehearse the batch A v25 catalog and permission drift")
    args = parser.parse_args()
    if args.truncate_long and args.provider != "pi":
        parser.error("--truncate-long requires Pi")
    if (args.truncate_long or args.long_delivery) and args.phase == "discussion":
        parser.error("long deliveries require a project phase")
    reports = args.reports.resolve()
    reports.mkdir(parents=True, exist_ok=True)
    assert not (reports / "data").exists(), "use a fresh evidence directory"
    host = None
    server = ThreadingHTTPServer(("0.0.0.0", 0), Model)
    server.harness_provider = args.provider
    server.long_delivery = args.long_delivery or args.truncate_long
    server.truncate_long = args.truncate_long
    server.docker_host = "127.0.0.1"
    if sys.platform.startswith("linux"):
        gateway = subprocess.check_output(
            ["docker", "network", "inspect", "bridge", "--format",
             "{{range .IPAM.Config}}{{println .Gateway}}{{end}}"], text=True,
        )
        server.docker_host = next(line for line in gateway.splitlines() if "." in line)
    server.audit_lock = threading.Lock()
    server.audit = []
    server.external_calls = 0
    server.fixture_wait = args.wait_seconds
    server.release_cancel = threading.Event()
    server.cancel_started = threading.Event()
    threading.Thread(target=server.serve_forever, daemon=True).start()

    def stop():
        if host is not None and host.poll() is None:
            host.send_signal(signal.SIGINT)
            try:
                host.wait(timeout=45)
            except subprocess.TimeoutExpired:
                host.kill()
                host.wait(timeout=5)
                raise

    def start(binary=None):
        nonlocal host
        binary = binary or args.binary
        data = reports / "data"
        if args.v24_binary and binary == args.v24_binary:
            data /= "core"
        log = reports / f"host-{time.time_ns()}.log"
        with log.open("w") as stream:
            host = subprocess.Popen([str(binary.resolve()), "--data", str(data), "--port", "0"],
                                    stdout=stream, stderr=subprocess.STDOUT)

        def endpoint():
            assert host.poll() is None, log.read_text()
            return next((line for line in log.read_text().splitlines() if line.startswith("http://127.0.0.1:")), None)

        client = Client(wait_for(endpoint, timeout=20))
        client.catalog_generation = client.rpc("query.template_catalog")["generation"]
        return client

    def restart():
        stop()
        return start()

    try:
        client = rehearse_upgrade(args, server, reports, start, stop) if args.v24_binary or args.v25_binary else start()
        # A cold container image build can outlast an ordinary RPC deadline.
        normal_timeout = client.timeout
        try:
            client.timeout = max(normal_timeout, 600)
            prepared = client.rpc("runtime.prepare", {"provider": args.provider})
        finally:
            client.timeout = normal_timeout
        (reports / "runtime.json").write_text(json.dumps(prepared, ensure_ascii=False, indent=2) + "\n")
        print(f"PASS {args.provider} runtime.prepare", flush=True)
        runtime = fixture_runtime(client, args.provider)
        if args.phase == "project":
            bind_discussion_harness(client, runtime[0], runtime[1])
            url = f"http://{server.docker_host}:{server.server_port}/v1"
            role, model, _ = create_agent(client, url, runtime)
        else:
            client, role, model = discussion(client, server, reports, restart, runtime)
        if args.phase != "discussion":
            workflow(client, server, reports, role, model, runtime)
    finally:
        server.release_cancel.set()
        stop()
        server.shutdown()
        server.server_close()
        (reports / "model-audit.json").write_text(json.dumps(server.audit, ensure_ascii=False, indent=2) + "\n")


if __name__ == "__main__":
    main()
