"""Test a direct SDK service release using only disposable Hosts and synthetic approvals.

The fixture projects real trial receipts into three decisions. It does not exercise the
intake Agents, customer sign-in or delegated engineering. No production URLs or keys
are accepted. Select the extracted SDK with DEVDESK_SDK.
"""

import argparse
import tempfile
import time
from pathlib import Path
from uuid import uuid4

import domain_service_release as samples
import release_smoke as smoke
from domain_services import External, wait
from release_races import gate, save
from release_restart import boot

CASES = ("direct", "restart-pilot", "wrong-order", "manual", "cancelled")
WORKER = """
export const handlers = {
  "release-probe.requirements": input => input,
  "release-probe.acceptance": ({candidate: c}) => ({
    build_id: c.build_id, archive_sha256: c.archive.sha256, sample_sha256: c.sample.sha256,
    passed: c.trial.passed && c.trial.cases.every(row => row.passed),
    checks: c.trial.cases.map(row => row.request_id)
  }),
  "release-probe.release": ({candidate: c, requirements}) => ({
    build_id: c.build_id, requirements_confirmation: c.requirements,
    open: requirements.complete && !requirements.open.length ? [] : ["Missing requirements"],
    archive_sha256: c.archive.sha256, review_digest: c.review_digest,
    title: c.title, domain: c.domain, baseline: c.baseline
  })
};
"""


def definition(model, mode):
    plan = samples.cases(1)
    plan["rollback_on_failure"] = mode != "manual"
    spec = model["service"]
    return {
        "blueprint": {
            "domain": model["domain"]["id"],
            "revision": model["domain"]["revision"],
            "items": [{"id": "D01." + plan["business_id"], "method": "sdk"}],
        },
        "verification": plan,
        "contract": {
            "business_id": plan["business_id"],
            "service": spec["id"],
            "version": spec["version"],
            "frontend": "headless",
            "delivery_modes": spec["modes"],
            "service_schema": {k: spec[k] for k in ("input_schema", "output_schema")},
            "requires_rpc": [],
        },
        "delivery_route": "direct",
        "model_revision": 1,
        "changes": [],
        "coverage": ["synthetic direct projection"],
        "complete": True,
        "open": [],
    }


def fixture(folder, model):
    """Reuse the legacy probe's human decision and release steps with package.prepare v2."""
    source = smoke.model()
    fields = {
        "blueprint": "object",
        "verification": "object",
        "contract": "object",
        "delivery_route": "string",
        "model_revision": "integer",
        "changes": "array",
        "coverage": "array",
        "complete": "boolean",
        "open": "array",
    }
    for name in ("brief", "requirements"):
        source["deliveries"][name]["fields"] = fields
    source["entities"]["case"]["fields"] = fields
    source["workers"]["requirements"].update(
        fields=fields, select={k: k for k in fields}
    )
    steps = {s["id"]: s for s in source["workflows"]["exercise"]["steps"]}
    steps["requirements"]["arguments"] = {
        k: {"input": "request", "pointer": "/" + k} for k in fields
    }
    source["bindings"]["build"] = "builtin-tool-package-prepare:2"
    steps["build"]["arguments"] = {
        "definition": {"step": "requirements", "pointer": ""},
        "title": {"literal": "Synthetic pilot"},
        "implementation": {
            "literal": {
                "route": "direct",
                "delegation_id": "",
                "model": model,
                "evidence": ["SDK declarative field projection"],
            }
        },
        "review": {
            "literal": {
                "passed": True,
                "evidence": ["Synthetic test model, no external I/O"],
            }
        },
    }
    for name in ("acceptance", "release"):
        source["deliveries"][name]["fields"]["build_id"] = "string"
        source["workers"][name]["fields"]["build_id"] = "string"
        source["workers"][name]["select"]["build_id"] = "build_id"
        steps[name]["arguments"]["build_id"] = {"literal": "pending"}

    return smoke.compile_fixture(folder, source_model=source, service_worker=WORKER)


def approve(client, scope, run, plan):
    for name in smoke.GATES:
        _, command = gate(client, scope, run, name)
        before = client.call("query.workflow_release", **scope, root=run)
        assert not before["items"]
        if name != "requirements":
            (build,) = before["builds"]
            candidate = build["value"]
            assert candidate["signature"] == "trusted" and candidate["plan"] == plan
            assert candidate["trial"]["passed"]
            for expected, actual in zip(
                plan["cases"], candidate["trial"]["cases"], strict=True
            ):
                assert actual["passed"] and actual["kind"] == expected["kind"]
                if expected["kind"] == "negative":
                    assert (
                        actual["status"] == "failed"
                        and expected["reason"] in actual["reason"]
                    )
                else:
                    assert actual["actual"]["label"] == expected["expected"]["label"]
        unrelated = {**command["payload"], "outputs": {"result": uuid4().hex}}
        try:
            client.call(
                "workflow.step.confirm",
                **{**command, "payload": unrelated, "command_id": uuid4().hex},
            )
        except smoke.Invalid:
            pass
        else:
            raise AssertionError("unrelated signature accepted")
        client.call("workflow.step.confirm", **command)
        print("Accepted", name, command["payload"]["execution_id"], flush=True)


def launch(client, folder, archive, request, out):
    scope = smoke.exercise(
        client,
        folder,
        archive,
        configure_only=True,
        publisher=request["blueprint"]["domain"],
    )
    owner = {
        "project_id": scope["project_id"],
        "epoch": scope["domain_epoch"],
        "entity_id": str(uuid4()),
    }
    case = client.call(
        "domain.entity.put",
        **owner,
        type_ref=smoke.DOMAIN + ".case:1",
        command_id=uuid4().hex,
        expected_revision=0,
        data=request,
    )
    run = client.call(
        "domain.workflow.start",
        **owner,
        expected_revision=case["revision"],
        command_id=uuid4().hex,
    )["execution_id"]
    try:
        approve(client, scope, run, request["verification"])
        job = smoke.wait_job(client, scope, run, "awaiting_first")
        assert len(set(job["approvals"])) == 3
        save(out, "awaiting_first", job)
        return scope, run, job
    except Exception:
        save(
            out,
            "failure",
            client.call(
                "query.domain.workflow",
                project_id=scope["project_id"],
                epoch=scope["domain_epoch"],
                execution_id=run,
            ),
        )
        save(
            out,
            "failure-release",
            client.call("query.workflow_release", **scope, root=run),
        )
        raise


def grant(client, job, other=False):
    plan = job["candidate"]["plan"]
    target = {
        "project_id": job["project"],
        "service": plan["service"],
        "version": plan["version"],
    }
    identity = dict(plan["pilot"])
    if other:
        identity["subject"] = uuid4().hex
    receipt = client.call("service.grant", **target, **identity, role="requester")
    return External(client.origin, target, receipt["token"])


def denied(caller, first, reason):
    try:
        caller.rpc("submit", request_key=uuid4().hex, input=first)
    except ValueError as exc:
        assert exc.args[0]["data"]["code"] == reason, exc.args
    else:
        raise AssertionError(f"expected {reason}")


def current(client, scope, run):
    (record,) = client.call("query.workflow_release", **scope, root=run)["items"]
    return record


def rollback(client, scope, run, job, out, mode):
    if mode == "manual":
        blocked = smoke.wait_job(client, scope, run, "blocked")
        save(out, "blocked", blocked)
        assert blocked["failed_at"] == "awaiting_first" and "first" not in blocked
        pending = client.call(
            "workflow.release.reconcile",
            **scope,
            command_id=uuid4().hex,
            expected_revision=current(client, scope, run)["revision"],
            release_id=job["release_id"],
            archive_sha256=job["installed_digest"],
            reason="Stop isolated synthetic pilot",
            action="rollback",
            previous_digest=None,
        )["value"]
        assert pending["state"] == "rolling_back"
    final = smoke.wait_job(client, scope, run, "rolled_back")
    save(out, "rolled_back", final)
    assert (
        final["release_id"] == job["release_id"] and final["restored"]["active"] is None
    )
    assert final["restored"]["projects"] == [job["project"]]
    states = [row["to"] for row in final["history"]]
    assert not {"awaiting_discovery", "handed_over"}.intersection(states)
    assert ("blocked" in states) == (mode == "manual")


def download(client, scope, run, job, pilot, record, out):
    rid = record["request_id"]
    file = next(f for f in record["files"] if f["kind"] == "final")
    with pilot.stream(
        "file", request_id=rid, file_id=file["file_id"], revision=file["revision"]
    ) as stream:
        contents = stream.read()
    expected = job["candidate"]["plan"]["first"]["expected"]
    assert smoke.digest(contents) == expected["detail"]["$sha256"]
    (out / "receipt.json").write_bytes(contents)
    published = smoke.wait_job(client, scope, run, "awaiting_discovery")
    assert published["first"]["request_id"] == rid and published["first"][
        "sha256"
    ] == smoke.digest(contents)
    save(out, "awaiting_discovery", published)
    return published["first"]


def discover(client, scope, run, job, pilot, other, first, out):
    assert pilot.rpc("list")["items"][0]["id"] == pilot.context["service"]
    delivered = smoke.wait_job(client, scope, run, "handed_over")
    save(out, "handed_over", delivered)
    assert (
        delivered["release_id"] == job["release_id"]
        and delivered["approvals"] == job["approvals"]
    )
    assert delivered["first"] == first
    assert other.rpc("list")["items"][0]["id"] == other.context["service"]
    new = other.rpc("submit", request_key=uuid4().hex, input={"name": "public"})
    public = wait(other, new["request_id"], ["completed"])
    save(out, "public", public)
    assert public["result"]["label"] == "public"


def exercise(binary, folder, out, mode):
    model = samples.model()
    request = definition(model, mode)
    archive = fixture(folder, model)
    with boot(folder, binary) as (client, interrupt):
        scope, run, job = launch(client, folder, archive, request, out)
        pilot = grant(client, job)
        deadline = time.monotonic() + 30
        while not pilot.rpc("list")["items"]:
            assert time.monotonic() < deadline, "pilot not opened"
            time.sleep(0.2)
        first = request["verification"]["first"]["input"]
        if mode in ("manual", "wrong-order"):
            first = {"name": "unexpected"}
        key = uuid4().hex
        if mode in ("direct", "restart-pilot"):
            other = grant(client, job, other=True)
            assert not other.rpc("list")["items"]
            denied(other, first, "permission_denied")
        rid = pilot.rpc("submit", request_key=key, input=first)["request_id"]
        if mode == "cancelled":
            pilot.rpc(
                "cancel",
                command_id=uuid4().hex,
                request_id=rid,
                reason="Withdraw own first order",
            )
        elif mode == "direct":
            assert (
                pilot.rpc("submit", request_key=key, input=first)["request_id"] == rid
            )
            denied(pilot, first, "blocked")
        record = wait(pilot, rid, ["cancelled" if mode == "cancelled" else "completed"])
        save(out, "first", record)
        if mode != "cancelled":
            assert record["result"]["label"] == first["name"]
        if mode in ("manual", "wrong-order", "cancelled"):
            return rollback(client, scope, run, job, out, mode)
        if mode == "direct":
            # Allow multiple release ticks. Reading the result alone must not publish.
            time.sleep(3)
            assert current(client, scope, run)["value"]["state"] == "awaiting_first"
            receipt = download(client, scope, run, job, pilot, record, out)
            return discover(client, scope, run, job, pilot, other, receipt, out)
        interrupt("before first download")
    with boot(folder, binary) as (client, interrupt):
        assert (
            smoke.wait_job(client, scope, run, "awaiting_first")["release_id"]
            == job["release_id"]
        )
        pilot.origin = client.origin
        assert pilot.rpc("submit", request_key=key, input=first)["request_id"] == rid
        receipt = download(client, scope, run, job, pilot, record, out)
        interrupt("before formal discovery")
    with boot(folder, binary) as (client, _):
        pilot.origin = other.origin = client.origin
        assert (
            smoke.wait_job(client, scope, run, "awaiting_discovery")["first"] == receipt
        )
        assert other.rpc("list")["items"][0]["id"] == other.context["service"]
        denied(other, first, "domain_busy")
        time.sleep(2)
        assert current(client, scope, run)["value"]["state"] == "awaiting_discovery"
        discover(client, scope, run, job, pilot, other, receipt, out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--host", type=Path, required=True, help="Candidate devdesk-host executable"
    )
    parser.add_argument(
        "--out",
        type=Path,
        required=True,
        help="Parent of new per-case evidence directories",
    )
    parser.add_argument(
        "--case",
        choices=CASES,
        action="append",
        help="Repeat to select cases, defaults to all",
    )
    args = parser.parse_args()
    if not __debug__:
        parser.error("Checks require Python assertions")
    if not args.host.is_file() or not (smoke.SDK / "cli/devdesk-domain.mjs").is_file():
        parser.error(
            "Provide --host and set DEVDESK_SDK to the extracted SDK directory"
        )
    for mode in args.case or CASES:
        out = args.out / mode
        out.mkdir(parents=True, mode=0o700)
        with tempfile.TemporaryDirectory(prefix="devdesk-release-service-") as folder:
            exercise(args.host.resolve(), Path(folder), out, mode)
        print("PASS", mode, out, flush=True)


if __name__ == "__main__":
    main()
