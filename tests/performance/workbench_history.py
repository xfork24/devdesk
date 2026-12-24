"""One finished Feature workflow with materials, execution records and role experience.

The managed Pi Harness runs in Docker against a model served by this process, so the Host
records everything the way it does for real work and no real model is called. Every reply
names its step or prompt, which is how the page benchmark tells one record from another.
"""
from __future__ import annotations

from contextlib import contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import sys
import threading
import time
import uuid
import zipfile

DOMAIN = "software-development"
HISTORY_PROJECT = "bench-experience-history"
FEATURE_TITLE = "性能基准：已完成的需求交付"
# The package's own role and deliveries, so the material and experience views are its pages.
ROLE_ID = f"{DOMAIN}.role-developer"
ROLE = f"{ROLE_ID}:2"
MANAGER_ROLE = f"{DOMAIN}.role-team-manager:2"
REQUEST_DELIVERY = f"{DOMAIN}.delivery-feature-request:3"
MATERIAL_DELIVERY = f"{DOMAIN}.delivery-benchmark-note"
# A workflow the benchmark adds to its copy of the package: agent steps only, so it needs
# neither a repository nor an approval.
WORKFLOW = f"{DOMAIN}.workflow-benchmark-delivery"
AGENT_NAME = "性能基准 Agent"
HARNESS = "builtin-harness-pi-managed:2"
NATIVE_TOOL = "builtin-tool-pi-native:2"
PERMISSION = "builtin-permission-harness-read-only:2"
# Step key and name, in dependency order.
STEPS = (("requirements", "整理需求"), ("design", "编写设计"), ("summary", "汇总交付"))
DISCUSSION = "BENCH_TALK"
STEP_MARK = "BENCH_STEP_"


def material_heading(key: str) -> str:
    return f"BENCH_MATERIAL_{key}"


class Model(BaseHTTPRequestHandler):
    """A streaming chat completion whose text depends only on the latest user message."""

    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        users = [json.dumps(row) for row in body["messages"] if row["role"] == "user"]
        step = next((key for key, _ in STEPS if any(STEP_MARK + key in row for row in users)), None)
        if step:
            text = "\n\n".join([f"# {material_heading(step)}", "## 结论"]
                               + [f"- 第 {n} 条结论：保持响应头与正文长度一致。" for n in range(1, 41)])
            content = json.dumps({"status": "completed", "summary": f"BENCH_RESULT_{step}",
                                  "outputs": {"result": text}}, ensure_ascii=False)
        else:
            content = f"{DISCUSSION}_REPLY：建议先核对接口契约，再补回归用例。"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        identifier = "chatcmpl-" + uuid.uuid4().hex
        try:
            for delta, finished in (({"role": "assistant"}, None), ({"content": content}, None),
                                    ({}, "stop")):
                row = {"id": identifier, "object": "chat.completion.chunk", "created": 1,
                       "model": body["model"],
                       "choices": [{"index": 0, "delta": delta, "finish_reason": finished}]}
                self.wfile.write(b"data: " + json.dumps(row).encode() + b"\n\n")
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except (BrokenPipeError, ConnectionResetError):
            pass


@contextmanager
def fixture_model():
    """Serve the model and yield the endpoint the Harness is configured with."""
    host = "127.0.0.1"
    if sys.platform.startswith("linux"):
        gateway = subprocess.check_output(
            ["docker", "network", "inspect", "bridge", "--format",
             "{{range .IPAM.Config}}{{println .Gateway}}{{end}}"], text=True)
        host = next(line for line in gateway.splitlines() if "." in line)
    server = ThreadingHTTPServer(("0.0.0.0" if host != "127.0.0.1" else host, 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield f"http://{host}:{server.server_port}/v1"
    finally:
        server.shutdown()
        server.server_close()


def benchmark_package(package: Path, target: Path) -> Path:
    """A copy of the domain package that also offers the fixture workflow to a Feature."""
    workflow = {"type": "workflow", "identity": WORKFLOW, "revision": 1, "name": "性能基准交付",
                "scope": "global", "data": {
                    "schema_version": 6, "orchestrator_role_ref": MANAGER_ROLE,
                    "inputs": {"feature": {"delivery_ref": REQUEST_DELIVERY}},
                    "stages": [{"key": "delivery", "name": "交付", "default_role_ref": ROLE}],
                    "steps": [
                        {"key": key, "name": name, "stage": "delivery",
                         "executor": {"type": "agent"}, "task_instructions": STEP_MARK + key,
                         "outputs": {"result": {"delivery_ref": MATERIAL_DELIVERY + ":1"}},
                         "dependencies": [STEPS[n - 1][0]] if n else []}
                        for n, (key, name) in enumerate(STEPS)]}}
    # Its own spec: the package's deliveries require sections the fixture has no use for.
    spec = {"type": "spec", "identity": f"{DOMAIN}.spec-benchmark-note", "revision": 1,
            "name": "性能基准材料规范", "scope": "global", "data": {
                "schema_version": 3, "body": "给出结论清单。",
                "checks": [{"key": "conclusion", "name": "结论", "instructions": "列出结论。"}]}}
    delivery = {"type": "delivery_type", "identity": MATERIAL_DELIVERY, "revision": 1,
                "name": "性能基准材料", "scope": "global", "spec_refs": [spec["identity"] + ":1"],
                "data": {"format": "markdown", "producer": {"kind": "agent"}}}
    with zipfile.ZipFile(package) as source:
        entries = {name: source.read(name) for name in source.namelist()}
    manifest = json.loads(entries["manifest.json"])
    model = json.loads(entries[manifest["entity_types"]])
    model[f"{DOMAIN}.feature:1"]["workflows"][f"{WORKFLOW}:1"] = {"input": "feature", "outputs": {}}
    catalog = json.loads(entries["configurations/manifest.json"])
    changed = {manifest["entity_types"]: model, "configurations/manifest.json": catalog}
    for record, folder in ((workflow, "workflows"), (delivery, "deliveries"), (spec, "specs")):
        path = f"{folder}/{record['identity']}-v1.json"
        catalog["types"][record["type"]].append(path)
        changed[f"configurations/{path}"] = record
    for name, value in changed.items():
        entries[name] = json.dumps(value, ensure_ascii=False).encode()
        manifest["files"][name] = hashlib.sha256(entries[name]).hexdigest()
    entries["manifest.json"] = json.dumps(manifest, ensure_ascii=False).encode()
    with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as copy:
        for name, body in entries.items():
            copy.writestr(name, body)
    return target


def wait(read, what: str, timeout: float = 600):
    until = time.monotonic() + timeout
    while time.monotonic() < until:
        value = read()
        if value is not None:
            return value
        time.sleep(0.5)
    raise TimeoutError(f"{what} did not finish within {timeout:g} seconds")


class Seeder:
    def __init__(self, api, epoch: int):
        self.api = api
        self.epoch = epoch
        self.generation = None

    def command(self, method: str, payload: dict, **params):
        if self.generation is not None:
            params["expected_catalog_generation"] = self.generation
        params.setdefault("target", None)
        params.setdefault("expected_revision", None)
        return self.api.call(method, command_id=str(uuid.uuid4()), payload=payload, **params)

    def create(self, kind: str, name: str, **payload) -> str:
        scope = payload.pop("scope", "global")
        return self.command(f"{kind}.create", {"name": name, "scope": scope, **payload},
                            **({"scope": "global"} if scope == "global" else {}))["id"]

    def harness(self, endpoint: str) -> str:
        """Prepare the Harness and the local model; return the capability Agents use."""
        self.api.call("runtime.prepare", provider="pi")
        self.generation = self.api.call("query.template_catalog")["generation"]
        resources = self.api.call("query.permission_resources", target_ref=HARNESS)
        binding = next(row for row in resources["targets"]
                       if row["target"]["revision_id"] == HARNESS)
        self.api.call("permission.binding.preflight", target=binding["target"],
                      permission_revision_id=PERMISSION)
        self.command("permission.bindings.apply", {"bindings": [{
            "target": binding["target"], "permission_revision_id": PERMISSION,
            "expected_revision": (binding["active"] or {}).get("revision", 0)}]})
        model = self.create("model", "性能基准模型", data={
            "provider": "pi-ollama", "model": "devdesk-benchmark-fixture", "endpoint": endpoint,
            "context_window": 32768, "max_output_tokens": 4096})
        return self.create("capability", "性能基准能力", model_ref=model, harness_ref=HARNESS,
                           tools=[NATIVE_TOOL], skills=[], data={})

    def project(self, title: str) -> str:
        return self.api.call("domain.project.create", epoch=self.epoch, domain_id=DOMAIN,
                             title=title, command_id=str(uuid.uuid4()))["id"]

    def feature(self, project: str) -> dict:
        return self.api.call(
            "domain.entity.put", project_id=project, epoch=self.epoch, entity_id=str(uuid.uuid4()),
            expected_revision=0, type_ref=f"{DOMAIN}.feature:1", command_id=str(uuid.uuid4()),
            data={"title": FEATURE_TITLE, "initial_requirement": "性能基准夹具"})

    def agent(self, project: str, capability: str) -> str:
        """A project Agent of the package's developer role on the local model."""
        return self.command("agent.create", {
            "name": AGENT_NAME, "scope": f"project:{project}", "role_ref": ROLE,
            "capability_ref": capability, "data": {}}, project_id=project,
            domain_epoch=self.epoch)["id"]

    def workflow(self, agent: str, project: str, feature: dict) -> None:
        """Run the agent steps on the Feature; each one delivers a Markdown material."""
        owner = self.api.call("query.execution_workspace", project_id=project,
                              domain_epoch=self.epoch)["active_project"]
        defaults = self.api.call("query.domain.active", domain_id=DOMAIN)["defaults"]
        self.command("project.configuration.update", {
            "workflow_ref": f"{WORKFLOW}:1",
            "role_agent_bindings": {**defaults["role_agent_bindings"], ROLE: agent},
            "orchestration": {"mode": "rust"}}, target=project,
            expected_revision=owner["revision"], project_id=project, domain_epoch=self.epoch)
        started = self.api.call("domain.workflow.start", epoch=self.epoch, project_id=project,
                                entity_id=feature["id"], expected_revision=feature["revision"],
                                command_id=str(uuid.uuid4()))

        def finished():
            view = self.api.call("query.workflow_instance", project_id=project,
                                 domain_epoch=self.epoch, id=started["execution_id"])
            status = view["record"]["data"]["status"]
            if status in ("failed", "cancelled", "needs_reconciliation"):
                raise RuntimeError([(row["step"], row["status"], row.get("reason"))
                                    for row in view["runtime"]["steps"]])
            return True if status == "completed" else None

        wait(finished, "the fixture workflow")

    def discuss(self, project: str, agent: str) -> None:
        """One project discussion: an experience entry that belongs to no Feature."""
        scope = {"project_id": project, "domain_epoch": self.epoch}
        owner = self.api.call("query.execution_workspace", **scope)["active_project"]
        session = self.command("session.open", {"agent": agent, "force_new": True},
                               target=project, expected_revision=owner["revision"], **scope)
        turn = self.command("conversation.send",
                            {"client_message_id": str(uuid.uuid4()), "input": DISCUSSION},
                            target=session["id"], expected_revision=session["revision"],
                            **scope)["id"]

        def finished():
            view = self.api.call("query.session", id=session["id"], **scope)
            row = next(item for item in view["turns"] if item["id"] == turn)
            if row["status"] in ("failed", "cancelled", "needs_reconciliation"):
                raise RuntimeError(f"fixture discussion: {view['events']}")
            return True if row["status"] == "completed" else None

        wait(finished, "the fixture discussion")

    def recorded(self, project: str) -> int:
        """Every turn becomes one entry of the role; wait until the Host has them all."""
        expected = len(STEPS) + 1

        def complete():
            page = self.api.call("query.role_experience", project_id=project,
                                 domain_epoch=self.epoch, role_id=ROLE_ID, summary_only=True,
                                 limit=10)
            return expected if page["total"] == expected else None

        return wait(complete, "the fixture role experience", timeout=120)

    def materials(self, project: str, feature: str) -> dict:
        """The material and session of each step, by step key."""
        scope = {"project_id": project, "domain_epoch": self.epoch, "owner_id": feature}
        outputs = self.api.call("query.workflow_materials", limit=50, **scope)["records"]
        runs = self.api.call("query.workflow_executions", view="directory", limit=100,
                             **scope)["records"]
        found = {}
        for key, name in STEPS:
            output = next(row for row in outputs if row["step"] == key)
            run = next(row for row in runs if row["id"] == output["execution_id"])
            found[key] = {"name": name, "output": output["id"], "session": run["session_id"]}
        return found


def seed_history(api, epoch: int) -> dict:
    """Build the finished work and return what the page benchmark must recognise.

    `api` has to run the package that `benchmark_package` wrote.
    """
    seeder = Seeder(api, epoch)
    with fixture_model() as endpoint:
        capability = seeder.harness(endpoint)
        project = seeder.project(HISTORY_PROJECT)
        feature = seeder.feature(project)
        agent = seeder.agent(project, capability)
        seeder.workflow(agent, project, feature)
        seeder.discuss(project, agent)
        experiences = seeder.recorded(project)
    return {"project": project, "feature": feature["id"], "feature_title": FEATURE_TITLE,
            "role": ROLE_ID, "experiences": experiences,
            "steps": seeder.materials(project, feature["id"])}
