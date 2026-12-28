"""Managed release, worker handoff, rollback and offline observation import."""

import base64
import hashlib
import http.cookiejar
import json
import os
import secrets
import subprocess
import urllib.request
import uuid

from domain_runtime import ROOT, port, until
from runtime_pool import post, stop


def _create_project(pool, root, env):
    number = port()
    url = f"http://127.0.0.1:{number}"
    client = urllib.request.build_opener(
        urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar())
    )

    def rpc(route, **payload):
        req = urllib.request.Request(
            url + route,
            data=json.dumps(payload).encode(),
            headers={"Content-Type": "application/json"},
        )
        with client.open(req, timeout=10) as response:
            if route == "/rpc":
                return json.load(response)
            return response.status == 200

    with (pool.out / "release-development.log").open("w") as log:
        process = subprocess.Popen(
            [pool.host, "--port", str(number), "--data", root / "data"],
            cwd=root,
            env=env,
            stdout=log,
            stderr=log,
        )
        try:

            def login():
                assert process.poll() is None, "Development host failed to start"
                return rpc("/session", access_token=env["DEVDESK_ACCESS_TOKEN"])

            until(login)
            reply = rpc(
                "/rpc",
                jsonrpc="2.0",
                id=1,
                method="project.create",
                params={
                    "command_id": uuid.uuid4().hex,
                    "payload": {"title": "Offline RSI"},
                },
            )
            assert "result" in reply, reply
            return reply["result"]["id"]
        finally:
            stop(process)


def _import(pool, page, project=None, overlap=False):
    # No development Host or scheduler ran while production was handling requests.
    root = pool.root / "development"
    root.mkdir(exist_ok=project is not None)
    env = {
        k: os.environ[k] for k in ("PATH", "TMPDIR", "LANG", "USER") if k in os.environ
    }
    env.update(
        HOME=str(root),
        DEVDESK_ACCESS_TOKEN=secrets.token_hex(32),
        DEVDESK_SDK=str(ROOT / "sdk/domain"),
    )
    suffix = "-overlap" if overlap else ("-followup" if project else "")
    project = project or _create_project(pool, root, env)
    evidence = pool.out / f"release-evidence{suffix}.json"
    evidence.write_text(json.dumps(page, indent=2))

    def run(source):
        return subprocess.run(
            [
                pool.host,
                "--role",
                "import-rsi",
                "--data",
                root / "data",
                "--project-id",
                project,
                "--source",
                source,
                "--evidence",
                evidence,
                "--page-digest",
                page["page_digest"],
            ],
            cwd=root,
            env=env,
            capture_output=True,
            check=False,
            timeout=30,
            text=True,
        )

    assert run("0" * 64).returncode != 0, "wrong source accepted"
    one = run(page["source"])
    assert one.returncode == 0, one.stderr
    receipt = json.loads(one.stdout)
    again = run(page["source"])
    assert again.returncode == 0, again.stderr
    assert json.loads(again.stdout) == receipt
    assert receipt["cursor"] == page["after"] + len(page["items"])
    assert receipt["chain"] == page["items"][-1]["chain"]
    assert receipt["signals"] + receipt["uses"] == (
        0 if overlap else len(page["items"])
    )
    (pool.out / f"release-import{suffix}.json").write_text(
        json.dumps(receipt, indent=2)
    )
    return project, receipt


def _sign(pool):
    # Ephemeral SDK key. The private key never leaves the signing process.
    script = """
    import { generateKeyPair, signZip } from "./sdk/domain/lib/sign.mjs";
    import { zip, unzip } from "./sdk/domain/lib/zip.mjs";
    import { createHash } from "node:crypto";
    import fs from "node:fs";
    const keys = generateKeyPair();
    const signer = {privateKeyPem: keys.privateKeyPem, keyId: "fixture", publisher: "isolated"};
    const original = fs.readFileSync(process.argv[1]);
    const entries = unzip(original);
    const program = "runtime/worker.mjs";
    const manifest = JSON.parse(entries["manifest.json"]);
    // Inject one reproducible workflow fault only into the disposable baseline.
    entries[program] = Buffer.from(entries[program].toString().replace("const { title } = input;",
      'const { title } = input; if (title === "retry-incident") throw new Error("fixture failure");'));
    manifest.files[program] = createHash("sha256").update(entries[program]).digest("hex");
    entries["manifest.json"] = Buffer.from(JSON.stringify(manifest));
    fs.writeFileSync(process.argv[2], signZip(zip(entries), signer).archive);
    fs.writeFileSync(process.argv[3], signZip(original, signer).archive);
    manifest.services[0].title = "incompatible contract";
    entries["manifest.json"] = Buffer.from(JSON.stringify(manifest));
    fs.writeFileSync(process.argv[4], signZip(zip(entries), signer).archive);
    console.log(JSON.stringify([keys.publicKeyBase64, generateKeyPair().publicKeyBase64]));
    """
    original = pool.cfg["packages"][pool.cfg["digest"]]
    signed = pool.root / "signed.zip"
    corrected = pool.root / "corrected.zip"
    key, other = json.loads(
        subprocess.check_output(
            [
                "node",
                "--input-type=module",
                "-e",
                script,
                original,
                signed,
                corrected,
                pool.root / "incompatible.zip",
            ],
            cwd=ROOT,
        )
    )
    digest = hashlib.sha256(signed.read_bytes()).hexdigest()
    trust = {
        "key_id": "fixture",
        "publisher": "isolated",
        "public_key": key,
        "added_at": 1,
    }
    pool.cfg.update(digest=digest, packages={digest: str(signed)}, trusted_keys=[trust])
    repaired = hashlib.sha256(corrected.read_bytes()).hexdigest()
    return other, repaired


def _replay_fixture(pool, incident, digest, frozen):
    # Evaluate only our own fixture with frozen input, no imports or effect
    # dispatch. This is a fixture check, not a sandbox for arbitrary code.
    script = """
    import vm from "node:vm";
    import fs from "node:fs";
    import {unzip} from "./sdk/domain/lib/zip.mjs";
    const worker = unzip(fs.readFileSync(process.argv[1]))["runtime/worker.mjs"];
    const fixture = new vm.SourceTextModule(worker.toString(), {
        context: vm.createContext({}, {codeGeneration: {strings:false, wasm:false}})
    });
    await fixture.link(() => { throw new Error("no imports"); });
    await fixture.evaluate({timeout: 1000});
    const step = fixture.namespace.handlers["intake-register.register"];
    console.log(JSON.stringify(step({mode:"none", input:JSON.parse(process.argv[2])})));
    """

    def run(package):
        return subprocess.run(
            [
                "node",
                "--experimental-vm-modules",
                "--input-type=module",
                "-e",
                script,
                pool.cfg["packages"].get(package, pool.root / "corrected.zip"),
                json.dumps(frozen),
            ],
            cwd=ROOT,
            capture_output=True,
            check=False,
            timeout=10,
            text=True,
        )

    old = run(pool.cfg["digest"])
    assert old.returncode and "fixture failure" in old.stderr
    fixed = run(digest)
    assert fixed.returncode == 0, fixed.stderr
    effect = json.loads(fixed.stdout)["effect"]
    assert effect["kind"] == "complete" and effect["result"]["title"] == frozen["title"]
    replay = {
        "evidence_id": incident["id"],
        "source": incident["release"],
        "package_digest": digest,
        "result": effect["kind"],
        "external_writes": 0,
    }
    path = pool.out / "release-replay.json"
    path.write_text(json.dumps(replay, indent=2))
    return hashlib.sha256(path.read_bytes()).hexdigest()


def rollout(pool, feedback=True):
    pool.cfg.update(managed_release=True, protocol=1)
    # No role on handler events. The explicitly authorized service feed
    # must share neither its cursor nor its grant with a named role.
    readers = {}
    for principal, position in [
        ("service-reader", None),
        ("other", "reviewer"),
        ("foreign", None),
    ]:
        token = secrets.token_hex(32)
        readers[principal] = token
        pool.cfg["tokens"][token] = {
            "principal": principal,
            "role": "evidence_reader",
            "position": position,
            "namespace": pool.cfg["namespace"],
            "tenant": pool.cfg["tenant"],
            "project_id": "foreign"
            if principal == "foreign"
            else pool.cfg["project_id"],
            "service": pool.cfg["service"],
        }
    other_key, repaired = _sign(pool)
    pool.start("control")
    trusted_key = pool.cfg["trusted_keys"][0]
    pool.cfg["trusted_keys"] = [{**trusted_key, "public_key": other_key}]
    untrusted = pool.start("runtime")
    assert untrusted.wait(timeout=10) != 0, "untrusted signature accepted"
    pool.cfg["trusted_keys"] = [trusted_key]

    def manage(op, **params):
        return post(pool.url, pool.tokens["admin"], "/release", dict(op=op, **params))

    def refuse(reason, fn):
        try:
            fn()
        except AssertionError as exc:
            assert reason in str(exc), exc
        else:
            raise AssertionError(f"expected refusal: {reason}")

    def stage(name, protocol, **extra):
        manifest = dict(
            pool.scope,
            environment=pool.cfg["namespace"],
            organization=pool.cfg["tenant"],
            protocol=protocol,
            package_digest=pool.cfg["digest"],
            bindings={"workflow": hashlib.sha256(name.encode()).hexdigest()},
        )
        manifest.update(extra)
        if "improvement" in manifest:
            manifest["bindings"]["workflow"] = manifest["package_digest"]
            refuse("missing_build_approval", lambda: manage("stage", manifest=manifest))
            manage(
                "authorize_improvement",
                action="build",
                approval="approve-workflow",
                manifest=manifest,
                source=page["source"],
                baseline=old,
            )
        return manage("stage", manifest=manifest)["release_id"]

    def decide(op, target, rev, percent=100):
        return manage(
            op,
            release_id=target,
            approval=f"change-{rev}",
            expected_revision=rev,
            percent=percent,
        )

    def submit(title, mode="none"):
        args = {
            "request_key": uuid.uuid4().hex,
            "input": {"title": title},
            "interaction_mode": mode,
        }
        return pool.rpc("submit", **args), args

    def complete(receipt, title):
        key = receipt["request_id"]
        snapshot = pool.wait(key, "completed")
        assert snapshot["release_id"] == receipt["release_id"]
        assert snapshot["result"]["title"] == title

    for role in ("requester", "reviewer", "observer"):
        refuse(
            "denied",
            lambda role=role: post(
                pool.url, pool.tokens[role], "/release", {"op": "evidence"}
            ),
        )
    old = stage("baseline", 1)
    new = stage("revision", 2)
    refuse("release_unavailable", lambda: decide("promote", old, 0))
    original = pool.start("runtime")
    old_node = until(lambda: manage("status")["ready"][old])[0]
    assert not manage("status")["ready"][new]
    first = decide("promote", old, 0)
    assert first == decide("promote", old, 0)
    held, params = submit("held-before-rollout", "interactive")
    assert held["release_id"] == old
    request = held["request_id"]
    interaction = pool.wait(request, "waiting_interaction")["interaction"]
    refuse("release_unavailable", lambda: decide("promote", new, 1))
    pool.cfg["protocol"] = 2
    pool.start("runtime")
    new_node = until(lambda: manage("status")["ready"][new])[0]
    assert new_node != old_node
    assert new_node in manage("status")["ready"][old]
    decide("promote", new, 1, percent=50)
    cohorts = set()
    for i in range(24):
        title = f"canary-{i}"
        receipt, args = submit(title)
        assert pool.rpc("submit", **args) == receipt
        cohorts.add(receipt["release_id"])
        complete(receipt, title)
        if cohorts == {old, new}:
            break
    assert cohorts == {old, new}
    decide("promote", new, 2)
    assert pool.rpc("submit", **params) == held
    changed, _ = submit("after-promotion")
    assert changed["release_id"] == new
    complete(changed, "after-promotion")
    refuse(
        "release_in_use", lambda: manage("retire", release_id=old, expected_revision=3)
    )
    refuse(
        "node_not_upgraded",
        lambda: manage(
            "raise_minimum",
            protocol=2,
            approval="upgrade",
            expected_revision=3,
        ),
    )
    # A draining worker cannot make itself eligible again just by reporting.
    manage("drain", node=old_node, expected_revision=3)
    refuse(
        "release_unavailable",
        lambda: manage("drain", node=new_node, expected_revision=3),
    )
    stop(original)
    pool.rpc(
        "respond",
        "reviewer",
        command_id=uuid.uuid4().hex,
        request_id=request,
        interaction_id=interaction["interaction_id"],
        revision=interaction["revision"],
        answer={},
        action="confirm",
    )
    complete(held, "held-before-rollout")
    archive = pool.archive(request)
    assert {e["release_id"] for e in archive["events"]} == {old}
    starts = [e["node"] for e in archive["events"] if e["type"] == "request.started"]
    assert starts[0] == old_node and starts[-1] == new_node
    decide("rollback", old, 3)
    after, _ = submit("after-rollback")
    assert after["release_id"] == old
    complete(after, "after-rollback")
    pool.archive(after["request_id"])
    rejected = stage("rejected", 2)
    decide("reject", rejected, 4)
    refuse("unknown_release", lambda: decide("promote", rejected, 5))
    status = manage("status")
    assert status["draining"][old_node] and status["active"] == old
    assert status["ready"][old] == [new_node] and status["available"]
    (pool.out / "release-status.json").write_text(json.dumps(status, indent=2))
    print(
        "E2/E3: rolling protocol, pinned handoff, canary, rollback, rejection OK",
        flush=True,
    )
    if not feedback:
        return
    failed, _ = submit("retry-incident")

    def incident_status():
        current = pool.rpc("get", request_id=failed["request_id"])
        assert current["status"] != "completed", current
        return current if current["status"] == "failed" else None

    incident = until(incident_status)
    page = manage("evidence")
    assert "held-before-rollout" not in json.dumps(page)
    assert request not in json.dumps(page)
    assert {row["release"] for row in page["items"]} == {old, new}
    assert len(page["items"]) == len({row["id"] for row in page["items"]}) == i + 5
    project, imported = _import(pool, page)
    assert imported["signals"] == 1

    def export(principal, op="evidence", **params):
        return post(pool.url, readers[principal], "/release", dict(op=op, **params))

    refuse("denied", lambda: export("service-reader", "status"))
    refuse("denied", lambda: export("foreign"))
    refuse("denied", lambda: export("other", position=None))
    hidden = export("other")
    assert hidden["items"] == [] and hidden["next_cursor"] == 0
    scoped = export("service-reader")
    assert len({page["source"], hidden["source"], scoped["source"]}) == 3
    assert scoped["items"] and scoped["items"] == page["items"]
    sync = __import__("runpy").run_path(str(ROOT / "scripts/domain/sync_evidence.py"))[
        "sync"
    ]
    private = pool.root / "reader.json"
    private.touch(mode=0o600)
    settings = {
        "host": str(pool.host),
        "endpoint": pool.url,
        "token": readers["service-reader"],
        "source": scoped["source"],
        "policy": "redacted/v1",
        "project": project,
        "data": str(pool.root / "development/data"),
        "state": str(pool.root / "stream"),
    }
    private.write_text(json.dumps(dict(settings, paused=True)))
    assert sync(private) == "paused"
    private.write_text(json.dumps(settings))
    assert sync(private) == "imported"
    assert sync(private) == "idle"
    _import(pool, scoped, project, overlap=True)
    post(
        pool.url,
        pool.tokens["admin"],
        "/rpc",
        {
            "method": "service.access.revoke",
            "params": dict(
                pool.scope,
                principal="service-reader",
                role="evidence_reader",
                expected_epoch=1,
                command_id=uuid.uuid4().hex,
            ),
        },
    )

    refuse("denied", lambda: export("service-reader"))
    try:
        sync(private)
    except urllib.error.HTTPError as e:
        assert e.code == 403
    else:
        raise AssertionError("revoked evidence reader")
    failure = page["items"][-1]
    assert failure["kind"] != "completed"
    replay = _replay_fixture(pool, failure, repaired, incident["input"])
    ticket = propose(
        pool,
        project,
        page,
        failure,
        repaired,
        "workflow",
        replay,
        "Repair retry-incident completion",
    )
    approval = {
        "ticket": ticket["ticket"],
        "source": page["source"],
        "candidate": repaired,
        "replay": replay,
        "evidence": failure["id"],
        "action": "approve_fixture_build",
    }
    path = pool.out / "release-build.json"
    path.write_text(json.dumps(approval, indent=2))
    proof = {
        "channel": "workflow",
        "evidence_id": failure["id"],
        "replay_receipt": replay,
        "build_receipt": hashlib.sha256(path.read_bytes()).hexdigest(),
    }
    # Every process started with only the baseline digest. Publish a new
    # signed ZIP to the already running cluster, then remove the local copy.
    assert repaired not in pool.cfg["packages"]
    refuse(
        "package_not_distributed", lambda: stage("repaired", 2, package_digest=repaired)
    )

    def upload(name):
        data = (pool.root / name).read_bytes()
        return {
            "package_digest": hashlib.sha256(data).hexdigest(),
            "content_base64": base64.b64encode(data).decode(),
        }

    request = upload("corrected.zip")
    refuse(
        "denied",
        lambda: post(
            pool.url,
            pool.tokens["requester"],
            "/release",
            {"op": "distribute", **request},
        ),
    )
    refuse(
        "package_digest_mismatch",
        lambda: manage("distribute", **dict(request, package_digest="f" * 64)),
    )
    refuse("untrusted_release", lambda: manage("distribute", **upload("intake.zip")))
    refuse(
        "incompatible_contract",
        lambda: manage("distribute", **upload("incompatible.zip")),
    )
    distributed = manage("distribute", **request)
    assert distributed["package_digest"] == repaired
    assert distributed["signature"] == "trusted"
    assert distributed["package"]["digest"] == repaired
    assert distributed["compatibility"]["baseline"] == pool.cfg["digest"]
    assert manage("distribute", **request) == distributed
    (pool.out / "release-distributed.json").write_text(
        json.dumps(distributed, indent=2)
    )
    (pool.root / "corrected.zip").unlink()
    fixed = stage("repaired", 2, package_digest=repaired, improvement=proof)
    until(lambda: manage("status")["ready"][fixed])
    decide("promote", fixed, 5, percent=50)
    for _ in range(24):
        test, _ = submit("canary-smoke")
        complete(test, "canary-smoke")
        if test["release_id"] == fixed:
            break
    assert test["release_id"] == fixed
    decide("promote", fixed, 6)
    retried, _ = submit("retry-incident")
    assert retried["release_id"] == fixed and retried["digest"] == repaired
    complete(retried, "retry-incident")
    manage("raise_minimum", protocol=2, approval="upgrade", expected_revision=7)
    status = manage("status")
    assert status["minimum_protocol"] == 2
    watch = status["improvements"][fixed]
    assert watch["change"] == proof and watch["baseline"] == old
    assert watch["actual_uses"] >= 2 and watch["last_usage"]["digest"] == repaired
    assert watch["uses"] >= 2 and watch["recurrences"] == 0, watch
    assert status["ready"][fixed] == [new_node]
    position = {"after": imported["cursor"], "source": imported["source"]}
    refuse("resync_required", lambda: manage("evidence", **position, previous="0" * 64))
    later = manage("evidence", **position, previous=imported["chain"])
    _, observed = _import(pool, later, project)
    assert observed["signals"] == 0 and observed["cursor"] == status["evidence_cursor"]
    assert sum(item["release"] == fixed for item in later["items"]) == watch["uses"]
    (pool.out / "release-observation.json").write_text(json.dumps(status, indent=2))
    print(
        "F: offline evidence import, isolated replay and workflow re-release OK",
        flush=True,
    )


def propose(pool, project, page, incident, candidate, channel, replay, task):
    root = pool.root / "development"
    proposal = {
        "project_id": project,
        "source": page["source"],
        "evidence_id": incident["id"],
        "candidate": candidate,
        "channel": channel,
        "replay_receipt": replay,
        "operator": "test-approver",
        "task": task,
    }
    file = pool.out / f"{channel}-proposal.json"
    file.write_text(json.dumps(proposal, indent=2))
    evidence = pool.out / f"{channel}-evidence.json"
    evidence.write_text(json.dumps(page))
    args = [
        pool.host,
        "--role",
        "import-rsi",
        "--data",
        root / "data",
        "--project-id",
        project,
        "--source",
        page["source"],
        "--evidence",
        evidence,
        "--page-digest",
        page["page_digest"],
        "--proposal",
        file,
        "--proposal-sha256",
    ]
    env = {
        k: os.environ[k] for k in ("PATH", "TMPDIR", "LANG", "USER") if k in os.environ
    }
    env.update(HOME=str(root), DEVDESK_SDK=str(ROOT / "sdk/domain"))

    def run(digest):
        return subprocess.run(
            [*args, digest],
            check=False,
            cwd=root,
            env=env,
            capture_output=True,
            text=True,
            timeout=30,
        )

    assert run("f" * 64).returncode != 0
    approved = hashlib.sha256(file.read_bytes()).hexdigest()
    first = run(approved)
    assert first.returncode == 0, first.stderr
    result = json.loads(first.stdout)
    assert result["authority"] == "development_only" and result["proposal"] == proposal
    assert (
        result["baseline"] == incident["release"]
        and json.loads(run(approved).stdout) == result
    )
    (pool.out / f"{channel}-ticket.json").write_text(json.dumps(result, indent=2))
    return result
