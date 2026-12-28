"""RSI handoff on a disposable project with a real binary rollout and role skill."""

import copy
import hashlib
import json
import os
import runpy
from pathlib import Path
from uuid import uuid4

from domain_runtime import ROOT, until
from runtime_agent import Turn, registrar_model
from runtime_pool import post, stop
from runtime_release import _import, _sign, propose
from runtime_upgrade import _refused


def uid():
    return uuid4().hex


def sha(data):
    return hashlib.sha256(data).hexdigest()


def package(pool):
    def configure(directory, manifest):
        target = "workflow.step.dispatch"
        manifest["requires"]["rpc"] = sorted({target, *manifest["requires"]["rpc"]})
        svc = manifest["services"][0]
        svc["operations"] = {
            "review": {
                "kind": "command",
                "target": target,
                "effect": "workflow",
                "input_schema": svc["input_schema"],
                "fixed": {"role": "registrar", "spec": "decision"},
            }
        }
        svc["resources"]["decision"] = {
            "type": "object",
            "required": ["decision"],
            "additionalProperties": False,
            "properties": {"decision": {"enum": ["register", "reject"]}},
        }
        with (directory / "runtime/worker.mjs").open("a") as f:
            f.write("""
handlers["intake-register.register"]=({input,state,receipt})=>state
 ? {state:null,effect:{kind:"complete",files:[],result:receipt.delivery}}
 : {state:{phase:"model"},effect:{kind:"workflow",operation:"review",input}};
""")

    path = pool.root / "role.zip"
    runpy.run_path(str(ROOT / "tests/fixtures/intake/build.py"))["build"](
        path, customize=configure
    )
    digest = sha(path.read_bytes())
    pool.cfg.update(digest=digest, packages={digest: str(path)})
    _sign(pool)


def submit(pool):
    return pool.rpc(
        "submit",
        request_key=uid(),
        interaction_mode="none",
        input={"title": "Registration 215"},
    )


def finish(pool, item, decision=None, live=False):
    rid = item["request_id"]
    pool.wait(rid, "waiting_agent")
    claim = pool.rpc("agent.claim", "worker", request_id=rid, command_id=uid())
    turn = Turn(pool.rpc, rid, claim)
    if live:
        assert claim["skill"]["role"] == "registrar" and claim["input"] == {
            "title": "Registration 215"
        }
        decision = turn.ask(
            "Follow the role instructions. Reply with JSON only.", claim["input"]
        )
        assert decision == {"decision": "register"}, decision
    ack = turn.call("deliver", delivery=decision)
    if ack["accepted"]:
        assert pool.wait(rid, "completed")["result"] == decision
    return ack


def campaign(pool):
    previous = Path(os.environ["DEVDESK_BASE_HOST"]).resolve()
    current = pool.host
    build = sha(current.read_bytes())
    assert sha(previous.read_bytes()) != build
    package(pool)
    role = "registrar"
    instructions = 'For registration requests output exactly {"decision":"register"}. Otherwise output {"decision":"reject"}.'
    skill = sha(json.dumps([role, instructions], separators=(",", ":")).encode())
    pool.cfg.update(
        managed_release=True,
        protocol=1,
        role_skills={skill: {"role": role, "instructions": instructions}},
    )
    pool.cfg["tokens"][pool.tokens["worker"]] = {
        "role": "agent",
        "principal": "registrar-agent",
    }
    agents = {role: {"principal": "registrar-agent", "model": registrar_model()}}
    pool.cfg["agents"] = agents
    pool.start("control")

    def manage(op, **kw):
        return post(pool.url, pool.tokens["admin"], "/release", dict(op=op, **kw))

    def choose(op, target, pct=100):
        return manage(
            op,
            release_id=target,
            expected_revision=manage("status")["revision"],
            approval=uid(),
            percent=pct,
        )

    def stage(m):
        return manage("stage", manifest=m)["release_id"]

    manifest = dict(
        pool.scope,
        environment=pool.cfg["namespace"],
        organization=pool.cfg["tenant"],
        protocol=1,
        package_digest=pool.cfg["digest"],
    )
    old = stage(manifest)
    # Reproduce an old deployment lacking a required Agent binding.
    pool.cfg.pop("agents")
    pool.host = previous
    worker = pool.start("runtime")
    until(lambda: manage("status")["ready"][old])
    choose("promote", old)
    bad = submit(pool)

    # A missing binding is an operator fault. It must stay actionable.
    incident = pool.wait(bad["request_id"], "blocked")
    assert incident["handling"]["code"] == "invalid_principal", incident
    assert incident["handling"]["responsible"] == "operator", incident
    stop(worker)
    pool.host = current
    # Old runtimes may not export blocked transitions. Reproduce the same fault
    # on the upgraded worker before changing either the binding or the protocol.
    before = manage("evidence")["items"]
    worker = pool.start("runtime")

    def resolve(row, action):
        pool.rpc(
            "resolve",
            "admin",
            request_id=bad["request_id"],
            revision=row["revision"],
            action=action,
            reason="Missing registrar binding",
            command_id=uid(),
        )

    resolve(incident, "resume")
    repeated = pool.wait(bad["request_id"], "blocked")
    assert repeated["revision"] > incident["revision"]
    assert repeated["handling"]["code"] == "invalid_principal", repeated
    page = manage("evidence")
    assert page["items"][:-1] == before and len(page["items"]) == len(before) + 1, page
    assert page["items"][-1]["kind"] == "step_failed", page
    project, imported = _import(pool, page)
    resolve(repeated, "cancel")
    pool.wait(bad["request_id"], "cancelled")
    assert manage("evidence")["items"] == page["items"]
    stop(worker)
    pool.cfg.update(protocol=2, agents=agents)
    # Replay in a separate ephemeral namespace. There is no production token,
    # external tool, or model session on this replay path.
    trial = copy.copy(pool)
    trial.cfg = dict(pool.cfg, namespace=uid(), managed_release=False)
    trial.fresh = True
    control = trial.start("control")
    runtime = trial.start("runtime")
    trial_item = submit(trial)
    approved = {"decision": "register"}
    replay_ack = finish(trial, trial_item, approved)
    assert replay_ack["accepted"]
    stop(runtime)
    stop(control)

    def candidate(channel, baseline, source, artifact, bindings, task, replay):
        event = source["items"][-1]
        assert event["release"] == baseline and event["kind"] != "completed"
        report = {
            "evidence": event["id"],
            "candidate": artifact,
            "external_writes": 0,
            "replay": replay,
        }
        file = pool.out / f"{channel}-replay.json"
        file.write_text(json.dumps(report, indent=2))
        proof = sha(file.read_bytes())
        ticket = propose(pool, project, source, event, artifact, channel, proof, task)
        change = {
            "channel": channel,
            "evidence_id": event["id"],
            "replay_receipt": proof,
            "build_receipt": ticket["ticket"],
        }
        m = dict(manifest, protocol=2, bindings=bindings, improvement=change)
        auth = {"source": source["source"], "baseline": baseline, "manifest": m}
        _refused("missing_build_approval", lambda: stage(m))
        _refused(
            "denied",
            lambda: post(
                pool.url,
                pool.tokens["worker"],
                "/release",
                dict(auth, op="authorize_improvement", action="build", approval=uid()),
            ),
        )
        _refused(
            "approval_scope_mismatch",
            lambda: manage(
                "authorize_improvement",
                action="build",
                approval=uid(),
                **dict(auth, source="0" * 64),
            ),
        )
        manage("authorize_improvement", action="build", approval=uid(), **auth)
        if channel == "platform":
            _refused("missing_restart_approval", lambda: stage(m))
            manage("authorize_improvement", action="restart", approval=uid(), **auth)
        return stage(m)

    platform = candidate(
        "platform",
        old,
        page,
        build,
        {"build": build},
        "Deliver runtime with role binding and verified executor build",
        replay_ack,
    )
    pool.start("runtime")
    pool.start("runtime")
    until(lambda: len(manage("status")["ready"][platform]) == 2)

    def deploy(target, live):
        choose("promote", target, 50)
        for _ in range(24):
            item = submit(pool)
            accepted = finish(
                pool, item, approved, live and item["release_id"] == target
            )
            assert accepted["accepted"]
            if item["release_id"] == target:
                break
        assert item["release_id"] == target
        choose("promote", target)
        item = submit(pool)
        assert item["release_id"] == target
        assert finish(pool, item, approved, live)["accepted"]
        status = manage("status")
        watch = status["improvements"][target]
        assert (
            watch["actual_uses"] >= 2
            and watch["recurrences"] == 0
            and watch["last_usage"]["used"]
        ), watch
        assert all(
            status["nodes"][n]["build_digest"] == build for n in status["ready"][target]
        )
        return watch

    platform_watch = deploy(platform, False)
    rejected = finish(pool, submit(pool), {"outcome": "ok"})
    assert not rejected["accepted"]
    later = manage(
        "evidence",
        after=imported["cursor"],
        source=imported["source"],
        previous=imported["chain"],
    )
    assert later["items"][-1]["kind"] == "delivery_rejected"
    _, second = _import(pool, later, project)
    # Compare rejected and repaired deliveries against the frozen Spec offline.
    import zipfile

    import jsonschema

    with zipfile.ZipFile(pool.cfg["packages"][pool.cfg["digest"]]) as archive:
        spec = json.loads(archive.read("manifest.json"))["services"][0]["resources"][
            "decision"
        ]
    validator = jsonschema.Draft202012Validator(spec)
    assert not validator.is_valid({"outcome": "ok"}) and validator.is_valid(approved)
    candidate_id = candidate(
        "agent",
        platform,
        later,
        skill,
        {"build": build, "skill": skill},
        instructions,
        {"rejected": rejected, "accepted": approved, "spec": spec},
    )
    until(lambda: len(manage("status")["ready"][candidate_id]) == 2)
    skill_watch = deploy(candidate_id, True)
    held = submit(pool)
    choose("rollback", platform)
    assert finish(pool, held, approved, True)["accepted"]
    rolled = submit(pool)
    assert (
        rolled["release_id"] == platform and finish(pool, rolled, approved)["accepted"]
    )
    final = manage(
        "evidence",
        after=second["cursor"],
        source=second["source"],
        previous=second["chain"],
    )
    _, observed = _import(pool, final, project)
    assert observed["signals"] == 0
    output = {
        "old": old,
        "platform": platform_watch,
        "agent": skill_watch,
        "rollback": platform,
        "uses": observed["uses"],
        "nodes": manage("status")["nodes"],
    }
    (pool.out / "campaign.json").write_text(json.dumps(output, indent=2))
    print(
        "I: delegated development, bound build, role skill, canary and rollback passed"
    )
