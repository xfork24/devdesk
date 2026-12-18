"""Interrupt an isolated synthetic H1 and retry a changed submission."""

import argparse
import io
import json
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Barrier
from uuid import uuid4
from zipfile import ZipFile

from release_smoke import (
    DOMAIN,
    ROOT,
    Client,
    Invalid,
    Reports,
    compile_fixture,
    create_host,
    exercise,
    wait_job,
    wait_signoff,
)
from report_materials import digest, excel


def save(out, name, value):
    (out / (name + ".json")).write_text(json.dumps(value, ensure_ascii=False, indent=2))


def wasm_worker(fixture):
    """Use the official WASM ABI so the crash test requires no Docker daemon."""
    directory = fixture.parent / "probe-worker"
    directory.mkdir()
    (directory / "Cargo.toml").write_text(
        '[package]\nname="release_probe"\nversion="0.1.0"\nedition="2024"\n'
        '[workspace]\n[lib]\npath="worker.rs"\ncrate-type=["cdylib"]\n'
        '[dependencies]\nserde_json="1"\n[profile.release]\nstrip=true\npanic="abort"\n'
    )
    (directory / "worker.rs").write_bytes(
        Path(__file__).with_name("release_probe.rs").read_bytes()
    )
    build = directory / "target"
    subprocess.run(
        [
            "cargo",
            "build",
            "--release",
            "--offline",
            "--target",
            "wasm32-unknown-unknown",
            "--target-dir",
            build,
        ],
        cwd=directory,
        check=True,
    )
    path = fixture / "domain.json"
    spec = json.loads(path.read_text())
    module = "runtime/worker.wasm"
    (fixture / spec["runtime"]["entry"]).unlink()
    (fixture / module).write_bytes(
        (build / "wasm32-unknown-unknown/release/release_probe.wasm").read_bytes()
    )
    spec["runtime"]["entry"] = module
    path.write_text(json.dumps(spec, ensure_ascii=False))


def gate(client, scope, root, name="requirements"):
    view, step = wait_signoff(client, scope, root, name)
    payload = {
        "step": name,
        "execution_id": step["id"],
        "input_digest": step["input_digest"],
        "outputs": step["outputs"],
        "accept_result": True,
        "reason": "Disposable synthetic test only.",
    }
    return view, {
        **scope,
        "target": root,
        "expected_revision": view["record"]["revision"],
        "command_id": uuid4().hex,
        "payload": payload,
    }


def start(client, scope, batch):
    files = [client.upload(scope, m, "input") for m in batch.request["materials"]]
    owner = {
        "epoch": scope["domain_epoch"],
        "project_id": scope["project_id"],
        "entity_id": str(uuid4()),
    }
    case = client.call(
        "domain.entity.put",
        **owner,
        type_ref=DOMAIN + ".case:1",
        command_id=uuid4().hex,
        expected_revision=0,
        data={"plan": batch.plan, "day": batch.day, "materials": files},
    )
    return client.call(
        "domain.workflow.start",
        **owner,
        expected_revision=case["revision"],
        command_id=uuid4().hex,
    )["execution_id"]


def attempt(client, method, args):
    try:
        return {"ok": True, "result": client.call(method, **args)}
    except Invalid as e:
        return {"ok": False, "error": e.details}


def wait_for_change(client, scope, root, patch):
    # A successful change RPC records intent before the active plan advances.
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        view = client.call(
            "query.domain.workflow",
            epoch=scope["domain_epoch"],
            project_id=scope["project_id"],
            execution_id=root,
        )
        if view["runtime"]["active_plan_revision_id"] != patch["plan_revision_id"]:
            return
        time.sleep(0.1)
    raise AssertionError("The prepared plan change was not activated")


def rebuild(client, scope, root, out, first):
    """Rebuild the same sources and compare every file except the signature time."""
    view, old = gate(client, scope, root, "acceptance")
    runtime = view["runtime"]
    step = next(s for s in runtime["plan"]["document"]["steps"] if s["key"] == "build")
    step["executor"]["arguments"]["implementation"]["value"]["evidence"] = [
        "Synthetic defect check repeated independently"
    ]
    patch = {
        "plan_revision_id": runtime["active_plan_revision_id"],
        "reason": "An isolated retest has a fresh source review. Rebuild and recheck before approval.",
        "operations": [{"type": "upsert_step", "step": step}],
    }
    preview = client.call(
        "query.workflow_change_preview", **scope, id=root, changeset=patch
    )
    assert set(preview["affected"]) == {"build", "acceptance", "release", "publish"}, (
        preview["affected"]
    )
    result = client.call(
        "workflow.change.apply",
        **scope,
        target=root,
        expected_revision=old["expected_revision"],
        command_id=uuid4().hex,
        payload={"changeset": patch, "preview_hash": preview["preview_hash"]},
    )
    save(out, "rebuild", {"previous": old, "preview": preview, "result": result})
    wait_for_change(client, scope, root, patch)
    _, current = gate(client, scope, root, "acceptance")
    assert old["payload"]["outputs"] != current["payload"]["outputs"]
    stale = attempt(
        client,
        "workflow.step.confirm",
        {
            **old,
            "command_id": uuid4().hex,
            "expected_revision": current["expected_revision"],
        },
    )
    assert not stale["ok"], stale
    release = client.call("query.workflow_release", **scope, root=root)
    assert len(release["builds"]) == 2 and not release["items"]
    new = next(
        b["value"]
        for b in release["builds"]
        if b["value"]["build_id"] != first["build_id"]
    )
    assert new["requirements"] == first["requirements"]
    assert release["builds"][0]["value"] == new

    def files(candidate):
        raw = client.post(
            "/materials/content", {**scope, "reference": candidate["archive"]}
        )
        assert digest(raw) == candidate["archive"]["sha256"]
        with ZipFile(io.BytesIO(raw)) as archive:
            contents = {n: digest(archive.read(n)) for n in archive.namelist()}
            signature = json.loads(archive.read("domain.sig.json"))
            signature.pop("signed_at")
            contents["domain.sig.json"] = signature
            return contents

    before, after = files(first), files(new)
    assert before == after
    save(out, "contents", after)
    assert new["sample"]["sha256"] == first["sample"]["sha256"]
    assert new["implementation"] != first["implementation"]
    save(out, "second-trial", {"stale": stale, "current": current, "release": release})
    client.call("workflow.step.confirm", **current)
    _, h3 = gate(client, scope, root, "release")
    client.call("workflow.step.confirm", **h3)
    wait_signoff(client, scope, root, None)
    job = wait_job(client, scope, root, "awaiting_first")
    save(out, "pilot", job)
    assert job["candidate"] == new and job["approvals"][0] == new["requirements"]
    assert len(set(job["approvals"])) == 3
    print(
        "Rebuilt identical content with a new signature time. Selected",
        new["build_id"],
        flush=True,
    )


def run(out, binary):
    archive = compile_fixture(out, prepare_ui=wasm_worker)
    batch = Reports()
    batch.setUp()
    hosts = []
    with create_host(out, binary, None, on_spawn=hosts.append, docker=False) as (
        client,
        token,
    ):
        scope = exercise(client, out, archive, configure_only=True)
        root = start(client, scope, batch)
        view, first = gate(client, scope, root)
        runtime = view["runtime"]
        inputs = runtime["inputs"]
        before = inputs["request"]["materials"][0]
        batch.rows[1][2] = 18
        batch.rows[3][2] = 36
        replacement = client.upload(scope, excel("工程量", batch.rows), "input")
        assert before["sha256"] != replacement["sha256"]
        inputs["request"]["materials"][0] = replacement
        patch = {
            "plan_revision_id": runtime["active_plan_revision_id"],
            "reason": "Replace corrected signed test evidence before approving the requirements",
            "operations": [{"type": "set_inputs", "inputs": inputs}],
        }
        preview = client.call(
            "query.workflow_change_preview", **scope, id=root, changeset=patch
        )
        save(
            out,
            "pending",
            {"first": first, "replace": replacement, "old": before, "preview": preview},
        )
        change = {
            **scope,
            "target": root,
            "expected_revision": first["expected_revision"],
            "command_id": uuid4().hex,
            "payload": {"changeset": patch, "preview_hash": preview["preview_hash"]},
        }
        barrier = Barrier(2)

        def rpc(c, name, args):
            barrier.wait()
            start = time.monotonic()
            result = attempt(c, name, args)
            return dict(start=start, end=time.monotonic(), **result)

        alternate = Client(client.origin, token, timeout=75)
        with ThreadPoolExecutor(max_workers=2) as pool:
            a = pool.submit(rpc, client, "workflow.step.confirm", first)
            b = pool.submit(rpc, alternate, "workflow.change.apply", change)
            race = {"sign": a.result(), "replace": b.result()}
        save(out, "race", race)
        print("race", {k: v.get("error", "ok") for k, v in race.items()}, flush=True)
        assert race["replace"]["ok"] and not race["sign"]["ok"], race
        assert max(v["start"] for v in race.values()) < min(
            v["end"] for v in race.values()
        )
        wait_for_change(client, scope, root, patch)
        _, current = gate(client, scope, root)
        assert current["payload"]["outputs"] != first["payload"]["outputs"]
        stale = attempt(
            client,
            "workflow.step.confirm",
            {
                **first,
                "expected_revision": current["expected_revision"],
                "command_id": uuid4().hex,
            },
        )
        assert not stale["ok"], stale
        release = client.call("query.workflow_release", **scope, root=root)
        assert not release["builds"] and not release["items"]
        assert release["decisions"][0]["data"]["materials"][0] == replacement
        save(out, "changed", {"stale": stale, "release": release, "current": current})
        signed = client.call("workflow.step.confirm", **current)
        hosts[-1].kill()
        hosts[-1].wait(timeout=5)
        save(out, "interrupted", {"signed": signed, "code": hosts[-1].returncode})
        print("H1 committed, isolated Host killed", flush=True)
    with create_host(out, binary, None, docker=False) as (client, token):
        resumed = client.call("query.workflow_release", **scope, root=root)
        save(out, "restart", resumed)
        assert not resumed["builds"]
        repeated = client.call("workflow.step.confirm", **current)
        assert repeated == signed
        save(out, "replayed", repeated)
        wait_signoff(client, scope, root, "acceptance")
        final = client.call("query.workflow_release", **scope, root=root)
        save(out, "accepted", final)
        assert not final["items"] and len(final["builds"]) == 1
        h1 = [d for d in final["decisions"] if d["kind"] == "requirements"]
        assert (
            len(h1) == 1
            and h1[0]["signed"]
            and h1[0]["output"] == current["payload"]["outputs"]["result"]
        )
        candidate = final["builds"][0]["value"]
        assert candidate["requirements"] == h1[0]["confirmation_id"]
        assert candidate["trial"]["trial"]["audit"]["totals"] == ["36", "12"]
        print(
            "H1 recovered",
            root,
            h1[0]["confirmation_id"],
            candidate["build_id"],
            flush=True,
        )
        rebuild(client, scope, root, out, candidate)
        print("PASS", root, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    if not __debug__:
        raise SystemExit("Do not disable the synthetic Host checks")
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--out", type=Path, help="New directory for this isolated run")
    args = parser.parse_args()
    if args.out:
        out = args.out.resolve()
        out.mkdir(parents=True, mode=0o700)
    else:
        parent = ROOT / "target/domain-onboarding/a23-check"
        parent.mkdir(parents=True, exist_ok=True)
        out = Path(tempfile.mkdtemp(dir=parent, prefix="race-"))
    print(out, flush=True)
    try:
        run(out, args.host.resolve())
    finally:
        (out / "publisher.ed25519.pem").unlink(missing_ok=True)
