"""Exercise the managed release engine in a disposable, synthetic-only Host.

The fixed Worker projects real platform evidence into three human-confirmed
outputs. This script signs only its own disposable test project. It accepts
neither an existing URL nor existing credentials or real business inputs.
"""

import argparse
import base64
import io
import json
import os
import re
import secrets
import shutil
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path
from uuid import uuid4

from openpyxl import load_workbook
from report_materials import ROOT, Reports, digest, material
from report_samples import generator
from trial import Client, Invalid

SDK = Path(os.environ.get("DEVDESK_SDK", ROOT / "sdk/domain")).resolve()
DOMAIN = "release-probe"
APP = "construction-daily"
GATES = ["requirements", "acceptance", "release"]
WORKER = """
export const handlers={
 "release-probe.requirements": input => input,
 "release-probe.acceptance": ({candidate}) => ({
   archive_sha256:candidate.archive.sha256, sample_sha256:candidate.sample.sha256,
   passed:candidate.trial.trial.audit.verified, checks:["Synthetic audit",candidate.trial.trial.execution_id]}),
 "release-probe.release": ({candidate, requirements}) => ({
   requirements_confirmation:candidate.requirements,
   open:requirements.complete && !requirements.open.length ? [] : ["Missing requirements"],
   archive_sha256:candidate.archive.sha256, review_digest:candidate.review_digest,
   title:candidate.title,domain:candidate.domain,baseline:candidate.baseline}),
};
"""


def model():
    inputs = {"plan": "object", "materials": "array", "day": "string"}
    types = {
        "brief": inputs,
        "requirements": {
            **inputs,
            "coverage": "array",
            "open": "array",
            "complete": "boolean",
        },
        "candidate": {
            "archive": "object",
            "trial": "object",
            "sample": "object",
            "manifest": "object",
            "domain": "string",
            "title": "string",
            "baseline": "object",
            "review_digest": "string",
            "signature": "string",
            "requirements": "string",
            "build_id": "string",
            "plan": "object",
            "implementation": "object",
        },
        "acceptance": {
            "passed": "boolean",
            "checks": "array",
            "archive_sha256": "string",
            "sample_sha256": "string",
        },
        "release": {
            "requirements_confirmation": "string",
            "open": "array",
            "archive_sha256": "string",
            "review_digest": "string",
            "title": "string",
            "domain": "string",
            "baseline": "object",
        },
        "published": {"release_id": "string", "domain": "string", "state": "string"},
    }
    deliveries = {
        key: {
            "fields": fields,
            "name": key,
            "acceptance": "Disposable synthetic fixture.",
        }
        for key, fields in types.items()
    }
    deliveries["candidate"]["producedBy"] = "build"
    deliveries["published"]["producedBy"] = "publish"
    workers = {}
    steps = []

    def decision(name):
        fields = types[name].copy()
        arguments = {}
        if name == "requirements":
            arguments = {k: {"input": "request", "pointer": "/" + k} for k in inputs}
            arguments.update(
                coverage={"literal": ["Two source files"]},
                open={"literal": []},
                complete={"literal": True},
            )
        else:
            # The SDK's stock mapping is replaced by WORKER when preparing
            # this disposable package, keeping the declared output contract.
            defaults = {
                "boolean": False,
                "array": [],
                "string": "pending",
                "object": {},
            }
            arguments = {k: {"literal": defaults[kind]} for k, kind in fields.items()}
            fields["candidate"] = "object"
            arguments["candidate"] = {"step": "build"}
            if name == "release":
                fields["requirements"] = "object"
                arguments["requirements"] = {"step": "requirements"}
        workers[name] = {
            "fields": fields,
            "select": {k: k for k in types[name]},
            "output": name,
        }
        steps.append(
            {
                "id": name,
                "name": name,
                "worker": name,
                "approval": "human",
                "output": name,
                "after": [steps[-1]["id"]] if steps else [],
                "arguments": arguments,
            }
        )

    decision("requirements")
    args = {k: {"step": "requirements", "pointer": "/" + k} for k in inputs}
    args.update(
        title={"literal": "Synthetic pilot"},
        implementation={
            "literal": {
                "route": "direct",
                "evidence": ["Target tool available"],
                "delegation_id": "",
            }
        },
    )
    steps.append(
        {
            "id": "build",
            "name": "Build",
            "after": ["requirements"],
            "operation": "build",
            "output": "candidate",
            "arguments": args,
        }
    )
    decision("acceptance")
    decision("release")
    steps.append(
        {
            "id": "publish",
            "name": "Publish",
            "after": ["release"],
            "operation": "publish",
            "output": "published",
            "arguments": {"candidate": {"step": "build"}},
        }
    )
    return {
        "schema_version": 1,
        "domain": {
            "id": DOMAIN,
            "name": "Release probe",
            "revision": 1,
            "version": "1.0.0",
        },
        "entry": {"workflow": "exercise", "mode": "rust"},
        "roles": {},
        "entities": {
            "case": {
                "name": "Case",
                "fields": inputs,
                "workflows": {"exercise": "request"},
            }
        },
        "bindings": {
            "build": "builtin-tool-package-prepare:2",
            "publish": "builtin-tool-package-release:1",
        },
        "deliveries": deliveries,
        "workers": workers,
        "workflows": {
            "exercise": {
                "name": "Exercise",
                "steps": steps,
                "result": "publish",
                "inputs": {"request": "brief"},
            }
        },
    }


def compile_fixture(
    root, holdout=False, *, source_model=None, prepare_ui=None, service_worker=None
):
    path = root / "fixture.json"
    path.write_text(json.dumps(source_model or model()))
    env = {
        "PATH": os.environ["PATH"],
        "HOME": str(root),
        "DEVDESK_PYTHON": sys.executable,
    }

    def cli(*args):
        subprocess.run(
            ["node", SDK / "cli/devdesk-domain.mjs", *args],
            cwd=root,
            env=env,
            check=True,
            stdout=subprocess.DEVNULL,
        )

    cli("keygen")
    cli("compile-model", path, "--out", "fixture")
    file = root / "fixture/catalog/workflow/exercise-v1.json"
    source = json.loads(file.read_text())
    for step in source["data"]["steps"]:
        if step["key"] in GATES:
            step["tags"] = ["required-decision:" + step["key"]]
            if step["key"] == "requirements" and service_worker:
                step["tags"] = ["required-decision:definition"]
            elif step["key"] == "requirements":
                step["tags"].append("decision-preview:material.process")
            if step["key"] == "release":
                step["tags"].append("decision-requirements:requirements")
            if step["key"] == "acceptance" and holdout:
                step["tags"].append("decision-holdout:material.process")
            step["allow_completion_override"] = False
    file.write_text(json.dumps(source))
    (root / "fixture/runtime/worker.mjs").write_text(service_worker or WORKER)
    if prepare_ui is not None:
        prepare_ui(root / "fixture")
    cli("build", "fixture", "--out", "fixture.zip")
    return base64.b64encode((root / "fixture.zip").read_bytes()).decode()


@contextmanager
def create_host(root, binary, web, *, on_spawn=None, docker=True):
    token = secrets.token_hex(32)
    env = {
        "PATH": os.environ["PATH"],
        "HOME": str(root),
        "DEVDESK_ACCESS_TOKEN": token,
        "DEVDESK_SDK": str(SDK),
        "DEVDESK_PYTHON": sys.executable,
        "LANG": "en_US.UTF-8",
        "DEVDESK_DOMAIN_SIGN_KEY": str(root / "publisher.ed25519.pem"),
    }
    if docker:
        context = subprocess.check_output(
            ["docker", "context", "inspect", "--format", "{{.Endpoints.docker.Host}}"],
            text=True,
        ).strip()
        assert context.startswith("unix://"), "Requires a local Docker context"
        env["DOCKER_HOST"] = context
    args = ["--web-dir", str(web.resolve())] if web else []
    log = root / "host.log"
    with log.open("w") as stream:
        host = subprocess.Popen(
            [
                binary,
                *args,
                "--host",
                "127.0.0.1",
                "--port",
                "0",
                "--data",
                root / "data",
            ],
            cwd=root,
            env=env,
            stdout=stream,
            stderr=stream,
        )
        try:
            if on_spawn is not None:
                on_spawn(host)
            deadline = time.monotonic() + 20
            while host.poll() is None and time.monotonic() < deadline:
                endpoint = re.search(r"http://127\.0\.0\.1:[1-9]\d*", log.read_text())
                if endpoint:
                    yield Client(endpoint[0], token, timeout=75), token
                    return
                time.sleep(0.2)
            raise RuntimeError("Cannot launch isolated test host")
        except Exception:
            print(log.read_text()[-1000:], file=sys.stderr)
            raise
        finally:
            host.terminate()
            try:
                host.wait(timeout=6)
            except subprocess.TimeoutExpired:
                host.kill()
                host.wait()


def wait_signoff(client, scope, root, name):
    deadline = time.monotonic() + 130
    while True:
        view = client.call(
            "query.domain.workflow",
            project_id=scope["project_id"],
            epoch=scope["domain_epoch"],
            execution_id=root,
        )
        steps = view.get("runtime", {}).get("steps", [])
        status = view["record"]["data"]["status"]
        if not name and status == "completed":
            return
        for step in steps:
            if step["status"] == "waiting_confirmation":
                assert name == step["step"]
                return view, step
        if (
            time.monotonic() > deadline
            or status in ("failed", "cancelled", "blocked", "needs_reconciliation")
            or any(
                s["status"] in ("failed", "needs_reconciliation", "waiting_input")
                for s in steps
            )
        ):
            raise AssertionError(
                (
                    name,
                    status,
                    [(s["step"], s["status"], s.get("reason")) for s in steps],
                )
            )
        time.sleep(0.2)


def wait_job(client, scope, root, state):
    deadline = time.monotonic() + 60
    while True:
        items = client.call("query.workflow_release", **scope, root=root)["items"]
        assert len(items) <= 1
        job = items[0]["value"] if items else {}
        if job.get("state") == state:
            return job
        if time.monotonic() > deadline or job.get("state") == "blocked":
            raise AssertionError({k: v for k, v in job.items() if k != "candidate"})
        time.sleep(0.2)


def exercise(
    client, folder, binary, holdout=None, *, configure_only=False, publisher=APP
):
    client.call(
        "domain.trust.add",
        key_id=publisher + "-key",
        publisher=publisher,
        public_key=(folder / "publisher.ed25519.pub").read_text().strip(),
    )
    review = client.call("domain.review", archive=binary)
    installed = client.call(
        "domain.install", archive=binary, approved_review_digest=review["review_digest"]
    )
    epoch = client.call("query.domain.active")["epoch"]
    status = client.call("domain.activate", epoch=epoch, digest=installed["digest"])
    epoch = status["epoch"]
    project = client.call(
        "domain.project.create",
        epoch=epoch,
        title="Synthetic probe",
        command_id=uuid4().hex,
    )["id"]
    scope = {"project_id": project, "domain_epoch": epoch}
    current = client.call("query.workspace", **scope)["active_project"]
    defaults = status["defaults"]
    config = {k: defaults[k] for k in ("workflow_ref", "standard_ref", "orchestration")}
    client.call(
        "project.configuration.update",
        **scope,
        target=project,
        command_id=uuid4().hex,
        expected_revision=current["revision"],
        payload={**config, "role_agent_bindings": {}},
    )
    if configure_only:
        return scope
    batch = Reports()
    batch.setUp()
    return publish(client, scope, batch, holdout=holdout)


def holdout_gate(
    client, scope, root, release, candidate, target, approval, batch, mode
):
    status = release["holdout"]
    assert status["state"] == "required" and status["required"] == (mode != "opt_in")
    if mode == "opt_in":
        assert status["can_opt_in"]

    def denied(method, message, **params):
        try:
            client.call(method, **params)
        except Invalid as error:
            assert message in str(error), error
            return error.details
        else:
            raise AssertionError(method + " should be rejected by " + " / " + message)

    if mode != "opt_in":
        denied(
            "workflow.step.confirm",
            "留验",
            **target,
            command_id=uuid4().hex,
            payload=approval,
        )
    with tempfile.TemporaryDirectory(prefix="isolated-holdout-") as folder:
        group = "holdout"
        generator.create_case(Path(folder), group, generator.CASES[group])

        def upload(name, purpose):
            raw = (Path(folder) / group / name).read_bytes()
            if purpose == "expected" and mode == "mismatch":
                book = load_workbook(io.BytesIO(raw))
                book.active["E3"] = 8765432
                payload = io.BytesIO()
                book.save(payload)
                raw = payload.getvalue()
            return client.upload(scope, material(name, raw), "holdout:" + purpose)

        inputs = [upload(name, "input") for name in ("工程量.xlsx", "人工.xlsx")]
        answer = upload("预期日报.xlsx", "expected")
    for ref in [
        answer,
        {"material_id": answer["material_id"], "sha256": answer["sha256"]},
    ]:
        # Full and minimal references must be denied before testing the digest.
        # Never reveal which kind of holdout was reached, its name, or its answer.
        refusal = denied(
            "material.process",
            "该材料不可用于当前操作",
            **scope,
            command_id=uuid4().hex,
            operation="inspect",
            materials=[ref],
        )
        detail = json.dumps(refusal, ensure_ascii=False)
        for secret in (answer["material_id"], answer["sha256"], "预期日报.xlsx", "holdout:", "8765432"):
            assert secret not in detail
    request = {
        **scope,
        "root": root,
        "command_id": uuid4().hex,
        "requirements_output": status["requirements_output"],
        "day": generator.CASES["holdout"][0],
        "materials": inputs,
        "expected": answer,
    }
    rpc = "workflow.release.holdout"
    if mode == "opt_in":
        denied(rpc, "明确选择", **request)
        request["opt_in"] = True
    denied(rpc, "完整需求", **{**request, "requirements_output": str(uuid4())})
    denied(rpc, "留验日期", **{**request, "day": batch.day})
    duplicate = client.upload(scope, batch.request["materials"][0], "holdout:input")
    denied(rpc, "复用", **{**request, "materials": [duplicate, inputs[1]]})
    response = client.call(rpc, **request)
    assert response["sealed"] and response == client.call(rpc, **request)
    denied(rpc, "固定", **{**request, "command_id": uuid4().hex})
    if mode == "opt_in":
        assert client.call("query.workflow_release", **scope, root=root)["holdout"][
            "required"
        ]
        denied(
            "workflow.step.confirm",
            "留验",
            **target,
            command_id=uuid4().hex,
            payload=approval,
        )
    deadline = time.monotonic() + 180
    while True:
        view = client.call("query.workflow_release", **scope, root=root)
        encoded = json.dumps(view)
        assert all(ref["material_id"] not in encoded for ref in inputs + [answer])
        assert answer["sha256"] not in encoded and "8765432" not in encoded
        state = view["holdout"]
        if state["state"] in ("failed", "passed") or time.monotonic() > deadline:
            break
        time.sleep(1)
    assert state["archive_sha256"] == candidate["archive"]["sha256"]
    if mode == "mismatch":
        assert state["state"] == "failed" and state["location"].endswith("!E3"), state
        denied(
            "workflow.step.confirm",
            "留验",
            **target,
            command_id=uuid4().hex,
            payload=approval,
        )
        denied(
            "workflow.step.confirm",
            "留验",
            **target,
            command_id=uuid4().hex,
            payload={**approval, "accept_result": False},
        )
        current = client.call(
            "query.domain.workflow",
            project_id=scope["project_id"],
            epoch=scope["domain_epoch"],
            execution_id=root,
        )
        plan_id = current["record"]["data"]["active_plan_revision_id"]
        # Nobody is asked to approve what cannot be approved.
        denied(
            "workflow.decision.request",
            "留验",
            **target,
            command_id=uuid4().hex,
            payload={
                "operation": "workflow.step.confirm",
                "plan_revision_id": plan_id,
                "reason": "Synthetic signoff request",
                "arguments": {
                    **approval,
                    "instance_id": root,
                    "plan_revision_id": plan_id,
                },
            },
        )
        view = client.call("query.workflow_release", **scope, root=root)
        assert not view["items"]
        assert not next(d for d in view["decisions"] if d["kind"] == "acceptance")[
            "signed"
        ]
        print(
            "PASS direct, deferred and requested confirmations blocked at H2, discrepancy at",
            state["location"],
            flush=True,
        )
        return
    assert state["state"] == "passed", state
    assert state["checked_cells"] == 21 and len(state["receipt"]) == 64
    assert state["execution_id"] != candidate["trial"]["trial"]["execution_id"]
    actual = client.post("/materials/content", {**scope, "reference": state["sample"]})
    assert digest(actual) == state["sample"]["sha256"]
    book = load_workbook(io.BytesIO(actual))
    assert list(book["日报"].values)[2:] == [
        tuple(r) for r in generator.CASES["holdout"][3]
    ]
    print(
        "PASS same archive in a second host, isolated inputs, 21 cells",
        state["receipt"],
        flush=True,
    )


def publish(
    client,
    scope,
    batch,
    before_release=None,
    holdout=None,
    *,
    withdraw_before=None,
    stop_after_approval=False,
):
    project = scope["project_id"]
    epoch = scope["domain_epoch"]
    evidence = [
        client.upload(scope, m, "input" if i < 2 else "template")
        for i, m in enumerate(batch.request["materials"])
    ]
    owner = {"epoch": epoch, "project_id": project, "entity_id": str(uuid4())}
    case = client.call(
        "domain.entity.put",
        **owner,
        type_ref=DOMAIN + ".case:1",
        command_id=uuid4().hex,
        expected_revision=0,
        data={"plan": batch.plan, "day": batch.day, "materials": evidence},
    )
    root = client.call(
        "domain.workflow.start",
        **owner,
        expected_revision=case["revision"],
        command_id=uuid4().hex,
    )["execution_id"]
    for name in GATES:
        view, step = wait_signoff(client, scope, root, name)
        release = client.call("query.workflow_release", **scope, root=root)
        assert not release["items"]
        decision = next(d for d in release["decisions"] if d["kind"] == name)
        assert not decision["signed"] and decision["accept_result"]
        assert all(d["signed"] for d in release["decisions"] if d["kind"] != name)
        if name == "release" and not holdout:
            assert not release["holdout"].get("can_opt_in")
            h1 = next(d for d in release["decisions"] if d["kind"] == "requirements")
            try:
                client.call(
                    "workflow.release.holdout",
                    **scope,
                    root=root,
                    opt_in=True,
                    command_id=uuid4().hex,
                    requirements_output=h1["output"],
                    day="2026-12-15",
                    materials=evidence[:2],
                    expected=evidence[0],
                )
            except Invalid as e:
                assert "不能追加" in str(e), e
            else:
                raise AssertionError("May not opt in after H2 signoff")
        approval = {
            "step": name,
            "execution_id": step["id"],
            "input_digest": step["input_digest"],
            "outputs": step["outputs"],
            "accept_result": True,
            "reason": "Isolated synthetic test only.",
        }
        target = {
            **scope,
            "target": root,
            "expected_revision": view["record"]["revision"],
        }
        if name == "requirements":
            if holdout:
                assert release["holdout"]["state"] == "waiting_requirements"
            assert not release["builds"]
        else:
            assert len(release["builds"]) == 1
            candidate = release["builds"][0]["value"]
            assert candidate["signature"] == "trusted"
            assert candidate["trial"]["trial"]["audit"]["totals"] == ["30", "12"]
            if name == "release":
                h1 = next(
                    d for d in release["decisions"] if d["kind"] == "requirements"
                )
                assert (
                    decision["data"]["requirements_confirmation"]
                    == candidate["requirements"]
                    == h1["confirmation_id"]
                )
                assert decision["data"]["open"] == []
            if name == "acceptance" and holdout:
                holdout_gate(
                    client,
                    scope,
                    root,
                    release,
                    candidate,
                    target,
                    approval,
                    batch,
                    holdout,
                )
                if holdout == "mismatch":
                    return None
            if name == "release" and before_release is not None:
                before_release(candidate)
        try:
            client.call(
                "workflow.step.confirm",
                **target,
                command_id=uuid4().hex,
                payload={**approval, "outputs": {"result": "wrong-output"}},
            )
        except Invalid:
            pass
        else:
            raise AssertionError("Rejected output identity was not enforced")
        if withdraw_before == name:
            import release_withdrawal as revocations

            if name == "requirements":
                revocations.duplicate_request(client, scope, root, target, approval)
            else:
                revocations.revoke_upstream(client, scope, root, name, target, approval)
            return root
        try:
            client.call(
                "workflow.step.confirm",
                **target,
                command_id=uuid4().hex,
                payload=approval,
            )
        except Invalid as e:
            if name != "release" or before_release is None or "项目范围" not in str(e):
                raise
            waiting = client.call("query.workflow_release", **scope, root=root)
            assert not waiting["items"]
            pending = next(d for d in waiting["decisions"] if d["kind"] == "release")
            assert pending["status"] == "waiting_confirmation"
            return scope, root, {"decision": pending, "error": e.details}
        print("Test gate", name, step["outputs"]["result"], flush=True)
    if stop_after_approval:
        assert before_release is None and withdraw_before is None
        return root, candidate["archive"]["sha256"]
    wait_signoff(client, scope, root, None)
    if before_release is not None:
        raise AssertionError(
            "Stale impact must be rejected before the release signature"
        )
    receipt = wait_job(client, scope, root, "awaiting_first")
    assert len(set(receipt["approvals"])) == 3
    assert receipt["installed_digest"] == candidate["archive"]["sha256"]
    return scope, root, receipt


def resume(client, folder, web, token, scope, root, prior):
    receipt = wait_job(client, scope, root, "awaiting_first")
    for field in ("release_id", "approvals", "project", "epoch", "installed_digest"):
        assert receipt[field] == prior[field]
    print(
        "Recovered original release after Host restart",
        receipt["release_id"],
        flush=True,
    )
    if web:
        generator.create_case(folder, "pilot", generator.CASES["pilot"])
        pilot = folder / "pilot"
        spec = json.loads((pilot / "expected.json").read_text())
        assert spec["day"] != prior["candidate"]["trial"]["trial"]["audit"]["day"]
        subprocess.run(
            [
                "node",
                Path(__file__).with_name("report_browser.mjs").resolve(),
                client.origin,
                receipt["project"],
                pilot,
                spec["day"],
            ],
            env={**os.environ, "DEVDESK_VERIFY_ACCESS_TOKEN": token},
            check=True,
            timeout=90,
        )
        receipt = wait_job(client, scope, root, "handed_over")
        output = (pilot / "rendered.xlsx").read_bytes()
        assert receipt["first"]["sha256"] == digest(output)
        assert list(load_workbook(io.BytesIO(output))["日报"].values) == list(
            load_workbook(pilot / "预期日报.xlsx")["日报"].values
        )
        assert receipt["first"]["audit"]["totals"] == ["41", "19"]
    print(
        "First delivery",
        root,
        receipt["state"],
        receipt["release_id"],
        receipt["project"],
    )
    record = client.call("query.workflow_release", **scope, root=root)["items"][0]
    request = dict(
        **scope,
        command_id=uuid4().hex,
        expected_revision=record["revision"],
        release_id=receipt["release_id"],
        action="rollback",
        reason="Restore isolated baseline",
        archive_sha256=receipt["installed_digest"],
        previous_digest=None,
    )
    try:
        client.call(
            "workflow.release.reconcile", **{**request, "archive_sha256": "0" * 64}
        )
    except Invalid:
        pass
    else:
        raise AssertionError("An unrelated package must not be rolled back")
    client.call("workflow.release.reconcile", **request)
    restored = wait_job(client, scope, root, "rolled_back")
    assert restored["restored"]["active"] is None
    assert restored["project"] == receipt["project"]
    assert client.call("workflow.release.reconcile", **request)["value"] == restored
    print("PASS restored previous activation, preserved project and replayed decision")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--web", type=Path)
    parser.add_argument(
        "--out", type=Path, help="New folder for browser pilot evidence"
    )
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--withdraw", action="store_true")
    modes.add_argument("--holdout", choices=["pass", "mismatch", "opt_in"])
    args = parser.parse_args()
    if args.out:
        if not args.web or args.withdraw or args.holdout == "mismatch":
            parser.error("--out requires a browser pilot with --web")
        args.out.mkdir(parents=True, mode=0o700)
    with tempfile.TemporaryDirectory(prefix="devdesk-release-probe-") as folder:
        root = Path(folder)
        archive = compile_fixture(root, args.holdout in ("pass", "mismatch"))
        if args.withdraw:
            import release_withdrawal as revocations

            with create_host(root, args.host.resolve(), args.web) as (client, token):
                scope = exercise(client, root, archive, configure_only=True)
                batch = Reports()
                batch.setUp()
                other = publish(client, scope, batch, withdraw_before="acceptance")
                publish(client, scope, batch, withdraw_before="release")
                _, run, pilot = publish(client, scope, batch)
                revoked = revocations.probe_pilot(
                    client, scope, run, pilot, other, batch, wait_job
                )
            with create_host(root, args.host.resolve(), args.web) as (client, token):
                revocations.recover(client, *revoked, wait_job)
                publish(client, scope, batch, withdraw_before="requirements")
            raise SystemExit(0)
        with create_host(root, args.host.resolve(), args.web) as (client, token):
            recovered = exercise(client, root, archive, args.holdout)
        if args.holdout == "mismatch":
            raise SystemExit(0)
        with create_host(root, args.host.resolve(), args.web) as (client, token):
            resume(client, root, args.web, token, *recovered)
            if args.out:
                scope, run, _ = recovered
                (record,) = client.call("query.workflow_release", **scope, root=run)[
                    "items"
                ]
                (args.out / "handed-over.json").write_text(
                    json.dumps(record, ensure_ascii=False, indent=2)
                )
                shutil.copytree(root / "pilot", args.out / "pilot")
