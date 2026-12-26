"""Opt-in live business role. Only synthetic input, isolated from all tools."""

import hashlib
import json
import runpy
import subprocess
import uuid

from domain_runtime import ROOT
from runtime_pool import stop


def package(pool):
    def configure(package, manifest):
        target = "workflow.step.dispatch"
        manifest["requires"]["rpc"] = sorted({target, *manifest["requires"]["rpc"]})
        service = manifest["services"][0]
        service["operations"] = {
            "review": dict(
                kind="command",
                target=target,
                effect="workflow",
                input_schema=service["input_schema"],
                fixed={"role": "registrar", "spec": "decision"},
            )
        }
        service["resources"]["decision"] = {
            "type": "object",
            "required": ["decision"],
            "additionalProperties": False,
            "properties": {"decision": {"enum": ["register", "reject"]}},
        }
        with (package / "runtime/worker.mjs").open("a") as f:
            f.write("""
handlers["intake-register.register"] = ({input,state,receipt}) => state
  ? {state:null,effect:{kind:"complete",files:[],result:receipt.delivery}}
  : {state:{phase:"review"},effect:{kind:"workflow",operation:"review",input}};
""")

    path = pool.root / "agent.zip"
    runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"](
        path, customize=configure
    )
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    pool.cfg.update(digest=digest, packages={digest: str(path)})


def exercise(pool):
    package(pool)
    agent = "test-registrar"
    pool.cfg.update(
        agents={
            "registrar": {"principal": agent, "model": "zai-coding-cn/glm-5.3-flash"}
        }
    )
    token = pool.tokens["worker"]
    pool.cfg["tokens"][token] = dict(role="agent", principal=agent)
    pool.start("control")
    a = pool.start("runtime")
    rid = pool.rpc(
        "submit",
        input={"title": "New registration request"},
        request_key=uuid.uuid4().hex,
    )["request_id"]
    pool.wait(rid, "waiting_agent")
    stop(a)
    claim = pool.rpc(
        "agent.claim", "worker", request_id=rid, command_id=uuid.uuid4().hex
    )
    assert claim["role"] == "registrar"
    assert claim["model"] == "zai-coding-cn/glm-5.3-flash"
    prompt = 'Classify request as register or reject. If title contains registration (case insensitive), choose register. Otherwise choose reject. Respond with JSON only, {"decision":"register"} or {"decision":"reject"}.'
    response = subprocess.run(
        [
            "pi",
            "--print",
            "--no-session",
            "--no-tools",
            "--no-mcp",
            "--no-extensions",
            "--no-skills",
            "--no-prompt-templates",
            "--no-context-files",
            "--model",
            claim["model"],
            "--system-prompt",
            prompt,
            json.dumps(claim["input"]),
        ],
        cwd=pool.root,
        capture_output=True,
        text=True,
        timeout=100,
        check=True,
    )
    delivery = json.loads(
        response.stdout.strip().removeprefix("```json").removesuffix("```")
    )
    assert delivery == {"decision": "register"}, str(delivery)[:250]
    pool.start("control")
    pool.start("runtime")
    args = dict(
        request_id=rid,
        command_id=uuid.uuid4().hex,
        grant=claim["grant"],
        delivery=delivery,
    )
    ack = pool.rpc("agent.deliver", "worker", **args)
    assert ack == pool.rpc("agent.deliver", "worker", **args)
    assert pool.wait(rid, "completed")["result"] == delivery
    events = pool.archive(rid)["events"]
    assert len([e for e in events if e["type"] == "delivery.accepted"]) == 1
    (pool.out / "agent.json").write_text(
        json.dumps(
            dict(
                request_id=rid,
                model=claim["model"],
                delivery=delivery,
                events=[e["type"] for e in events],
            )
        )
    )
    print("Live agent with isolated tools, delivery replay and handoff OK")
