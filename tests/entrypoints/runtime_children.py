"""Several private children of one request, on both hosts, and what production refuses beforehand."""

import base64
import hashlib
import io
import json
import os
import subprocess
import sys
import uuid
import zipfile
from pathlib import Path

from domain_runtime import ROOT, until
from domain_services import Client, External, activate, start, stop, wait
from runtime_nested import CHILD
from runtime_nested import package as delegated
from runtime_pool import crash, post
from runtime_release import _sign
from runtime_scenes import main, scene

DOMAIN = "order-check"
PARENT = f"{DOMAIN}.decide"
CHECKS = ("stock", "price", "credit")
GRANTS = {f"{DOMAIN}.{name}": {"version": 1, "relay": ["reviewer"]} for name in CHECKS}
CLI = ["node", ROOT / "sdk/domain/cli/devdesk-domain.mjs"]


def build(root):
    archive = root / "order-check.zip"
    source = ROOT / "tests/fixtures/order-check"
    subprocess.run([*CLI, "build", source, "--out", archive], check=True)
    return archive


def deploy(pool, archive=None, service=PARENT, grants=GRANTS):
    archive = archive or build(pool.root)
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    pool.scope["service"] = service
    pool.cfg.update(
        service=service,
        digest=digest,
        packages={digest: str(archive)},
        internal_services=grants,
    )
    return archive


def caller(pool, role="requester"):
    return External(pool.url, pool.scope, pool.tokens[role])


def submit(client, plan, mode="none", **more):
    return client.rpc(
        "submit",
        request_key=uuid.uuid4().hex,
        input={"order": "A-1", "plan": plan, **more},
        interaction_mode=mode,
    )["request_id"]


def after(client, rid):
    return wait(client, rid, ["completed"])["result"]


def overlap(checks):
    """How long the handlers of all these children computed at the same time."""
    spans = [one["result"] for one in checks]
    return min(s["to"] for s in spans) - max(s["from"] for s in spans)


def answer(client, reviewer, rid, known=()):
    """Answers the question of one child, which its parent has passed on."""

    def asked():
        found = client.rpc("get", request_id=rid)
        assert found["status"] in ("queued", "running", "waiting_interaction"), found
        question = found["interaction"]
        return question if question and question["data"]["check"] not in known else None

    question = until(asked, 60)
    reviewer.rpc(
        "respond",
        request_id=rid,
        command_id=uuid.uuid4().hex,
        interaction_id=question["interaction_id"],
        revision=question["revision"],
        action="confirm",
        answer={"by": "editor"},
    )
    return question["data"]["check"]


def children(client, reviewer):
    """What the parent and its caller see, whichever host runs the package."""
    slow = dict.fromkeys(CHECKS, 2500)
    all_well = submit(client, "together", work_ms=slow)
    one_fails = submit(client, "together", work_ms=slow, refuse=["credit"])
    found = {"overlap_ms": overlap(after(client, all_well)["checks"].values())}
    refused = after(client, one_fails)
    found["overlap_of_two_ms"] = overlap(
        [refused["checks"][n] for n in ("stock", "price")]
    )
    # The refusal comes first and is no success: the parent waits for the next one.
    pauses = {"stock": 3, "credit": 3600}
    first = submit(client, "first", refuse=["price"], wait_seconds=pauses)
    in_turn = submit(client, "in_turn", refuse=["stock", "credit"])
    asking = submit(client, "together", "interactive", ask=["stock", "price"])
    seen = []
    for _ in range(2):
        seen.append(answer(client, reviewer, asking, seen))
    found["asked"] = sorted(seen)
    for name, rid in (("first", first), ("in_turn", in_turn), ("asking", asking)):
        found[name] = plain(after(client, rid))
    found["refused"] = plain(refused)
    return found


def plain(result):
    """The result without the times of day."""
    for one in result["checks"].values():
        if one.get("result"):
            one["result"] = {k: v for k, v in one["result"].items() if k == "by"}
    return result


def development(pool, archive):
    host, origin = start(pool.host, pool.root / "dev", None, pool.out)
    try:
        admin = Client(origin, timeout=90)
        target = activate(admin, archive, PARENT)
        for name in CHECKS:
            epoch = admin.call("query.domain.active", domain_id=DOMAIN)["epoch"]
            project = admin.call(
                "domain.project.create",
                epoch=epoch,
                domain_id=DOMAIN,
                title=name,
                command_id=uuid.uuid4().hex,
            )["id"]
            admin.call(
                "service.bind",
                **target,
                target_project_id=project,
                target_service=f"{DOMAIN}.{name}",
                target_version=1,
                enabled=True,
                organization="company-one",
                source="site",
                review=True,
            )
        people = []
        for subject, role in (("alice", "requester"), ("editor", "reviewer")):
            grant = admin.call(
                "service.grant",
                **target,
                source="site",
                subject=subject,
                role=role,
                organization="company-one",
            )
            people.append(External(origin, target, grant["token"]))
        return children(*people)
    finally:
        stop(host)


def told(code, status="failed"):
    return {"status": status, "error_code": code}


def both(args):
    """Three children at once of which one fails, the first of three, one after another, and
    two that ask a person: the same on both hosts."""
    with scene(args, lease_ms=15000) as pool:
        archive = deploy(pool)
        pool.start("control")
        pool.start("runtime")
        found = {"cluster": children(caller(pool), caller(pool, "reviewer"))}
        found["development"] = development(pool, archive)
        keep(pool, "both", found)
        for seen in found.values():
            assert seen.pop("overlap_ms") > 0, "the children took turns"
            assert seen.pop("overlap_of_two_ms") > 0, "the children took turns"
        assert found["cluster"] == found["development"], found
        seen = found["cluster"]
        refused = seen["refused"]["checks"]["credit"]
        assert (
            refused["status"] == "failed" and refused["handler_code"] == "over_limit"
        ), seen
        assert "credit" in refused["error_message"], seen
        assert seen["refused"]["passed"] == ["stock", "price"], seen
        assert not seen["refused"]["accepted"], seen
        assert seen["first"]["passed"] == ["stock"], seen
        ended = {name: one["status"] for name, one in seen["first"]["checks"].items()}
        assert ended == {
            "stock": "completed",
            "price": "failed",
            "credit": "cancelled",
        }, seen
        assert seen["in_turn"]["accepted"], seen
        tries = {
            name: one["revision"] for name, one in seen["in_turn"]["checks"].items()
        }
        assert tries == {"stock": 2, "price": 1, "credit": 2}, seen
        assert seen["asked"] == ["price", "stock"], seen
        assert seen["asking"]["checks"]["price"]["result"] == {"by": "editor"}, seen


def keep(pool, name, found):
    (pool.out / f"{name}.json").write_text(
        json.dumps(found, indent=2, ensure_ascii=False) + "\n"
    )


def counted(events, kind):
    return [event["type"] for event in events].count(kind)


def moved(args):
    """A node is lost while the children compute, a request with children is cancelled, and a
    node with a single place for handlers lets them take turns."""
    with scene(args, lease_ms=3000) as pool:
        deploy(pool)
        pool.start("control")
        node = pool.start("runtime")
        client = caller(pool)
        rid = submit(client, "together", work_ms={"price": 6000, "credit": 6000})

        def one_done():
            rows = pool.row(rid)
            if rows["status"] != "running":
                return None
            family = [rows.get("child") or {}, *(rows.get("children") or [])]
            return [one.get("status") for one in family].count("completed") == 1

        until(one_done)
        crash(node)
        pool.start("runtime", parallel_children=0)
        result = after(client, rid)
        assert result["accepted"], result
        events = pool.archive(rid)["events"]
        for kind in ("child.completed", "child.adopted"):
            assert counted(events, kind) == 3, (kind, [e["type"] for e in events])
        assert len({e["node"] for e in events if e["type"] == "request.started"}) == 2
        # The second node has no place beside the request's own.
        assert overlap([result["checks"][n] for n in ("price", "credit")]) <= 0, result

        waiting = submit(
            client, "together", work_ms={"stock": 3000}, wait_seconds={"credit": 3600}
        )
        # The parent enters running before its first handler creates any children.
        def dispatched():
            row = pool.row(waiting)
            children = row.get("children") or []
            if row["status"] == "running" and len(children) == len(CHECKS):
                return {child["id"] for child in children}

        dispatched_ids = until(dispatched, 60)
        assert len(dispatched_ids) == len(CHECKS)
        client.rpc("cancel", request_id=waiting, command_id=uuid.uuid4().hex)
        wait(client, waiting, ["cancelled"])
        entry = until(
            lambda: pool.rpc("archive", "admin", request_id=waiting).get(
                "content_base64"
            )
        )
        last = json.loads(base64.b64decode(entry))["events"][-1]["checkpoint"]
        assert {one["id"] for one in last["children"]} == dispatched_ids, last
        assert {one["status"] for one in last["children"]} == {"cancelled"}, last
        keep(pool, "moved", {"events": [e["type"] for e in events], "cancelled": last})


def refused(pool, archive, **change):
    """What the offline check answers about the package."""
    keys = ("service", "version", "internal_services", "packages")
    profile = pool.root / "profile.json"
    profile.write_text(json.dumps({**{key: pool.cfg[key] for key in keys}, **change}))
    command = [*CLI, "preflight", archive, "--target", profile, "--host", pool.host]
    proc = subprocess.run(command, capture_output=True, text=True, check=False)
    return proc.stderr if proc.returncode else ""


def turned_away(pool):
    """A running deployment does not take in a package that needs more than it offers."""
    _sign(pool)
    pool.cfg.update(managed_release=True, protocol=1)
    pool.start("control")
    lacking = io.BytesIO()
    with (
        zipfile.ZipFile(pool.root / "scene.zip") as old,
        zipfile.ZipFile(lacking, "w") as new,
    ):
        for name in old.namelist():
            data = old.read(name)
            if name == "manifest.json":
                manifest = json.loads(data)
                manifest["requires"]["extensions"] = [
                    "engineering.git/1",
                    "engineering.tests/1",
                ]
                manifest["services"][0]["materials"] = ["recognize", "pdf_merge"]
                data = json.dumps(manifest).encode()
            new.writestr(name, data)
    data = lacking.getvalue()
    request = {
        "op": "distribute",
        "package_digest": hashlib.sha256(data).hexdigest(),
        "content_base64": base64.b64encode(data).decode(),
    }
    try:
        post(pool.url, pool.tokens["admin"], "/release", request)
    except AssertionError as error:
        code, body = error.args[0]
        said = body.decode(errors="replace")
        assert code == 400 and "package_unsupported" in said, said
        return said
    raise AssertionError("the package was taken in")


def project_only(pool):
    """Read another enabled package's project baseline. Production has no such catalog."""
    import shutil

    source = pool.root / "project-only"
    shutil.copytree(ROOT / "tests/fixtures/order-check", source)
    method = "query.domain.extension_targets"
    domain = source / "domain.json"
    domain.write_text(
        json.dumps({**json.loads(domain.read_text()), "requires": {"rpc": [method]}})
    )
    path = source / "services/decide/service.json"
    service = json.loads(path.read_text())
    service["operations"] = {
        "baseline": {"target": method, "kind": "query", "effect": "status"}
    }
    service["input_schema"]["properties"]["target_digest"] = {"type": "string"}
    path.write_text(json.dumps(service))
    handler = source / "services/decide/src/handler.mjs"
    handler.write_text("""
export const handlers = {"order-check.decide": ({state,receipt}) => !state
  ? {state:{read:true},effect:{kind:"business",operation:"baseline"}}
  : {state:{done:true},effect:{kind:"complete",files:[],result:{digest:receipt.digest}}}};
""")
    archive = pool.root / "project-only.zip"
    subprocess.run([*CLI, "build", source, "--out", archive], check=True)
    refusal = refused(pool, archive)
    assert "unsupported_operation" in refusal and method in refusal, refusal
    host, origin = start(pool.host, pool.root / "project-host", None, pool.out)
    try:
        admin = Client(origin, timeout=90)
        target = pool.root / "intake.zip"
        activate(admin, target, "intake-register.register")
        digest = hashlib.sha256(target.read_bytes()).hexdigest()
        scope = activate(admin, archive, PARENT)
        grant = admin.call(
            "service.grant",
            **scope,
            source="site",
            subject="alice",
            role="requester",
            organization="company-one",
        )
        client = External(origin, scope, grant["token"])
        actual = after(client, submit(client, "first", target_digest=digest))
        assert actual["digest"] == digest, actual
        return {
            "refused": refusal,
            "sha256": hashlib.sha256(archive.read_bytes()).hexdigest(),
            "read_on_host": actual["digest"],
        }
    finally:
        stop(host)


def offered(args):
    """AK-13: one answer before anything runs, and it names everything that is missing."""
    with scene(args) as pool:
        found = {"upload": turned_away(pool)}
        archive = deploy(pool)
        found["order-check"] = refused(pool, archive)
        assert found["order-check"] == "", found
        profile = pool.root / "profile.json"
        model = ROOT / "tests/fixtures/domain-models/intake-register.json"
        output = pool.root / "model-without-target-service"
        missing = subprocess.run(
            [
                *CLI,
                "compile-model",
                model,
                "--out",
                output,
                "--target",
                profile,
                "--host",
                pool.host,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert missing.returncode and not output.exists()
        assert "未找到公开服务" in missing.stderr and PARENT in missing.stderr, (
            missing.stderr
        )

        def targeted(command, source, error=None):
            accepted = error is None
            out = pool.root / ("candidate-" + source.name + ".zip")
            proc = subprocess.run(
                [
                    *CLI,
                    command,
                    source,
                    "--target",
                    profile,
                    "--host",
                    pool.host,
                    *(["--out", out] if command == "build" else []),
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            assert (proc.returncode == 0) == accepted, (proc.stdout, proc.stderr)
            if command == "build":
                assert out.exists() == accepted
                if accepted:
                    assert out.read_bytes() == archive.read_bytes()
            if not accepted:
                assert error in proc.stderr, proc.stderr

        for cmd in ("check", "build"):
            targeted(cmd, ROOT / "tests/fixtures/order-check")
        found["not granted"] = refused(pool, archive, internal_services={})
        assert "nested_denied" in found["not granted"], found
        for name in CHECKS:
            assert f"{DOMAIN}.{name}" in found["not granted"], found
        forgets = {"execution_v1": {"version": 1, "effects": ["complete", "fail"]}}
        undeclared = changed(pool.root, "undeclared", decide={"resources": forgets})
        found["undeclared"] = refused(pool, undeclared)
        assert "capability_denied call" in found["undeclared"], found
        reads = {name: {"materials": ["recognize"]} for name in CHECKS}
        lacking = changed(pool.root, "lacking", **reads)
        found["lacking"] = refused(pool, lacking)
        for cmd in ("check", "build"):
            targeted(cmd, pool.root / "lacking", "nested_effect_denied")
        for name in CHECKS:
            assert f"{DOMAIN}.{name} nested_effect_denied" in found["lacking"], found
        found["project_only"] = project_only(pool)
        for cmd in ("check", "build"):
            targeted(cmd, pool.root / "project-only", "unsupported_operation")
        found["portable_sha256"] = hashlib.sha256(archive.read_bytes()).hexdigest()
        keep(pool, "offered", found)


def builtin(args):
    """AK-13 for the two packages the platform ships, built from this checkout."""
    with scene(args) as pool:
        deploy(pool)
        found = {}
        for name, service, extensions in (
            (
                "software-development",
                "intake",
                ["engineering.git/1", "engineering.tests/1"],
            ),
            ("domain-onboarding", "intake", ["engineering.git/1"]),
        ):
            built = pool.root / f"{name}.zip"
            script = ROOT / "plugins" / name / "build.py"
            subprocess.run(
                [sys.executable, script, built], check=True, capture_output=True
            )
            said = refused(pool, built, service=f"{name}.{service}")
            found[name] = said
            assert "package_unsupported" in said and "missing_extension" in said, found
            assert all(extension in said for extension in extensions), found
        keep(pool, "builtin", found)


def changed(root, label, **change):
    """The package with other words in the contracts of the services named."""
    source = root / label
    subprocess.run(
        ["cp", "-R", ROOT / "tests/fixtures/order-check", source], check=True
    )
    for name, more in change.items():
        path = source / "services" / name / "service.json"
        path.write_text(json.dumps({**json.loads(path.read_text()), **more}))
    built = root / f"{label}.zip"
    subprocess.run([*CLI, "build", source, "--out", built], check=True)
    return built


OUTER = f"{DOMAIN}.outer"
HANDLER = """
const decide = { call_key: "decide", call_revision: 1 };
const outer = ({ input, state, receipt }) => {
  if (!state)
    return { state: { phase: "called" }, effect: { kind: "call", ...decide, service: "order-check.decide",
      version: 1, budget: 1, interaction_mode: "none", input } };
  if (state.phase === "called")
    return { state: { phase: "adopted" }, effect: { kind: "adopt", ...decide, files: [] } };
  return { state: { phase: "done" }, effect: { kind: "complete", files: [], result: receipt.result } };
};
export const handlers = { "order-check.outer": outer };
"""


def outer(root):
    """The package with a service around the one that calls the three checks."""
    source = root / "outer"
    changed(root, source.name, decide={"internal": True})
    contract = json.loads((source / "services/decide/service.json").read_text())
    del contract["internal"]
    contract.update(
        id=OUTER, handler=OUTER, dependencies=[{"service": PARENT, "version": 1}]
    )
    service = source / "services/outer"
    (service / "src").mkdir(parents=True)
    (service / "service.json").write_text(json.dumps(contract))
    (service / "src/handler.mjs").write_text(HANDLER)
    domain = json.loads((source / "domain.json").read_text())
    domain["runtime"]["handlers"][OUTER] = {"entry": "services/outer/handler.mjs"}
    (source / "domain.json").write_text(json.dumps(domain))
    built = root / "with-outer.zip"
    subprocess.run([*CLI, "build", source, "--out", built], check=True)
    return built


def within(args):
    """A child goes on with the first of its own children and cancels the others while they
    compute. What they would have said comes too late and changes nothing."""
    with scene(args, lease_ms=15000) as pool:
        grants = {**GRANTS, PARENT: {"version": 1, "relay": ["reviewer"]}}
        deploy(pool, outer(pool.root), OUTER, grants)
        pool.start("control")
        pool.start("runtime")
        client = caller(pool)
        found = {}
        for later in (50, 150, 300, 450, 700):
            work = {"stock": 600, "price": 600 + later, "credit": 660 + later}
            rid = submit(client, "first", work_ms=work)
            seen = wait(client, rid, ["completed", "failed", "blocked"])
            found[later] = {
                "status": seen["status"],
                "error": seen.get("error"),
                "checks": plain(seen["result"])["checks"] if seen["result"] else None,
            }
        keep(pool, "within", found)
        for seen in found.values():
            assert seen["status"] == "completed", found
            ended = {name: one["status"] for name, one in seen["checks"].items()}
            assert ended["stock"] == "completed", found
            # One that was done before it was cancelled counts as well.
            assert set(ended.values()) <= {"completed", "cancelled"}, found


def upgraded(args):
    """A request that an older Host left at the question of its only child goes on."""
    with scene(args, lease_ms=4000) as pool:
        current, pool.host = pool.host, Path(os.environ["DEVDESK_BASE_HOST"]).resolve()
        assert current.read_bytes() != pool.host.read_bytes(), "use two distinct builds"
        grants = {CHILD: {"version": 1, "relay": ["reviewer"]}}
        deploy(pool, delegated(pool.root), "intake-register.register", grants)
        pool.start("control")
        pool.start("runtime")
        args = {"input": {"title": "review title"}, "interaction_mode": "interactive"}
        rid = pool.rpc("submit", request_key=uuid.uuid4().hex, **args)["request_id"]
        question = pool.wait(rid, "waiting_interaction")["interaction"]
        before = pool.row(rid)
        for proc in pool.processes:
            crash(proc)
        pool.host = current
        pool.start("control")
        pool.start("runtime")
        pool.rpc(
            "respond",
            "reviewer",
            request_id=rid,
            command_id=uuid.uuid4().hex,
            action="confirm",
            interaction_id=question["interaction_id"],
            revision=question["revision"],
            answer={},
        )
        done = pool.wait(rid, "completed")
        assert done["result"] == {"confirmed": True, "title": "review title"}, done
        stored = pool.row(rid)
        # A single child is stored where it was.
        assert (
            "children" not in stored and stored["child"]["id"] == before["child"]["id"]
        ), stored
        keep(pool, "upgraded", {"before": before, "after": stored})


CASES = {
    "both": both,
    "moved": moved,
    "within": within,
    "offered": offered,
    "builtin": builtin,
    "upgraded": upgraded,
}

if __name__ == "__main__":
    main(__doc__, CASES)
