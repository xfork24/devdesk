"""Focused SDK/Host smoke test of the generated configured report entry.

Run against a newly built Host only. All inputs and projects are disposable.
"""

import argparse
import base64
import io
import json
import os
import re
import secrets
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from uuid import uuid4

from domain_client import Client
from material_v4 import reconciliation
from openpyxl import load_workbook
from report_materials import ROOT, Reports, digest


def upload(client, scope, m):
    content = base64.b64decode(m["content_base64"])
    upload = client.call(
        "material.begin",
        **scope,
        command_id=uuid4().hex,
        name=m["name"],
        sha256=m["sha256"],
        size=len(content),
        purpose="input",
    )
    query = urllib.parse.urlencode(
        {**scope, "upload_id": upload["upload_id"], "sha256": m["sha256"], "offset": 0}
    )
    with client.http.open(
        urllib.request.Request(
            client.origin + "/materials/chunk?" + query,
            data=content,
            headers={"Content-Type": "application/octet-stream"},
        ),
        timeout=20,
    ) as response:
        assert json.load(response)["offset"] == len(content)
    return client.call("material.commit", **scope, upload_id=upload["upload_id"])


def exercise(origin, archive, proof, output, browser=False, multi=False):
    client = Client(origin)
    body = base64.b64encode(archive.read_bytes()).decode()
    review = client.call("domain.review", archive=body)
    installed = client.call(
        "domain.install", archive=body, approved_review_digest=review["review_digest"]
    )
    current = client.call("query.domain.active")
    epoch = client.call(
        "domain.activate", digest=installed["digest"], epoch=current["epoch"]
    )["epoch"]
    project = client.call(
        "domain.project.create",
        epoch=epoch,
        title="Generated report",
        command_id=uuid4().hex,
    )["id"]
    scope = {"project_id": project, "domain_epoch": epoch}
    current = client.call("query.workspace", **scope)["active_project"]
    defaults = proof["defaults"]
    configuration = {
        "standard_ref": defaults["standard_ref"],
        "workflow_ref": defaults["workflow_ref"],
        "orchestration": defaults["orchestration"],
        "role_agent_bindings": defaults.get("role_agent_bindings", {}),
    }
    client.call(
        "project.configuration.update",
        **scope,
        target=project,
        command_id=uuid4().hex,
        expected_revision=current["revision"],
        payload=configuration,
    )
    batch = Reports()
    batch.setUp()
    if multi:
        batch.request = reconciliation()
        batch.day, batch.plan = batch.request["day"], batch.request["plan"]
    domain = batch.plan["domain"]["id"]
    refs = [upload(client, scope, m) for m in batch.request["materials"]]
    preview = client.call(
        "material.process",
        **scope,
        command_id=uuid4().hex,
        operation="preview",
        materials=refs,
        day=batch.day,
        plan=batch.plan,
    )
    if multi:
        assert preview["samples"][0]["values"][5:7] == ["20", "3"]
    else:
        assert preview["samples"][0]["values"][-3:] == ["30", "12", "2.50"], preview
    assert preview["plan_digest"] == proof["plan_digest"]
    short = [{k: x[k] for k in ("material_id", "sha256")} for x in refs]
    assert (
        client.call(
            "material.process",
            **scope,
            command_id=uuid4().hex,
            operation="preview",
            materials=short,
            day=batch.day,
            plan=batch.plan,
        )
        == preview
    )
    for bad in [{**short[0], "sha256": "0" * 64}, {**refs[0], "purpose": "forged"}]:
        try:
            client.call(
                "material.process",
                **scope,
                command_id=uuid4().hex,
                operation="inspect",
                materials=[bad],
            )
        except RuntimeError:
            pass
        else:
            raise AssertionError("A conflicting attachment must not resolve")
    try:
        client.call(
            "material.process",
            **scope,
            command_id=uuid4().hex,
            operation="render",
            materials=refs,
            day="2026-11-01",
            plan=batch.plan,
        )
    except RuntimeError as failure:
        assert "业务日期" in str(failure), failure
    else:
        raise AssertionError("unexpected acceptance of wrong business day")
    owner = {"epoch": epoch, "project_id": project, "entity_id": str(uuid4())}
    entity = client.call(
        "domain.entity.put",
        **owner,
        expected_revision=0,
        type_ref=domain + ".batch:1",
        command_id=uuid4().hex,
        data={"materials": refs, "revision": 1, "day": batch.day},
    )
    start = {
        **owner,
        "expected_revision": entity["revision"],
        "command_id": uuid4().hex,
    }
    receipt = client.call("domain.workflow.start", **start)
    assert client.call("domain.workflow.start", **start) == receipt
    deadline = time.monotonic() + 30
    while True:
        view = client.call(
            "query.domain.workflow",
            project_id=project,
            epoch=epoch,
            execution_id=receipt["execution_id"],
        )
        if view["record"]["data"]["status"] == "completed":
            break
        if time.monotonic() > deadline or any(
            s["status"] in ("failed", "needs_input")
            for s in view.get("runtime", {}).get("steps", [])
        ):
            (output / "failed.json").write_text(
                json.dumps(view, ensure_ascii=False, indent=2)
            )
            raise RuntimeError(f"report execution failed, see {output / 'failed.json'}")
        time.sleep(0.2)
    assert view["record"]["data"]["workflow_ref"] == proof["defaults"]["workflow_ref"]
    submissions = client.call(
        "query.domain.entities",
        project_id=project,
        epoch=epoch,
        types=[domain + ".workbook:1"],
    )["records"]
    assert (
        len(submissions) == 1
        and submissions[0]["origin"]["root_id"] == receipt["execution_id"]
    )
    result = submissions[0]["data"]
    assert result["verified"] and result["plan_digest"] == preview["plan_digest"]
    with client.request(
        "/materials/content", {**scope, "reference": result["output"]}
    ) as file:
        data = file.read()
    assert digest(data) == result["sha256"] == result["output"]["sha256"]
    if multi:
        assert preview["projection_digest"] == result["projection_digest"]
        assert [c.value for c in load_workbook(io.BytesIO(data))["Check"][3]] == [
            "A",
            "03",
            100,
            80,
            77,
            20,
            3,
            2,
            0.77,
        ]
    else:
        assert [c.value for c in load_workbook(io.BytesIO(data))["日报"][3]] == [
            "一",
            "A",
            30,
            12,
            2.5,
        ]
    if browser:
        second = client.call(
            "domain.project.create",
            epoch=epoch,
            title="Browser day",
            command_id=uuid4().hex,
        )["id"]
        # A deployed pilot project is configured by the Host before hand-off.
        second_scope = {"project_id": second, "domain_epoch": epoch}
        initial = client.call("query.workspace", **second_scope)["active_project"]
        client.call(
            "project.configuration.update",
            **second_scope,
            target=second,
            command_id=uuid4().hex,
            expected_revision=initial["revision"],
            payload=configuration,
        )
        for item in batch.request["materials"]:
            (output / item["name"]).write_bytes(
                base64.b64decode(item["content_base64"])
            )
        subprocess.run(
            [
                "node",
                str(Path(__file__).with_name("report_browser.mjs").resolve()),
                origin,
                second,
                str(output),
                batch.day,
                "reject",
                "multi" if multi else "",
            ],
            check=True,
            timeout=90,
        )
        assert (output / "rendered.xlsx").read_bytes() == data
        print("Browser download verified")
    print(
        json.dumps(
            {
                "execution_id": receipt["execution_id"],
                "sha256": result["sha256"],
                "row_count": result["row_count"],
                "plan_digest": result["plan_digest"],
            }
        )
    )


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--sdk", type=Path, default=ROOT / "sdk/domain")
    parser.add_argument("--output", type=Path)
    parser.add_argument(
        "--web", type=Path, help="Built Web Core. Also run the real browser path."
    )
    parser.add_argument(
        "--multi", action="store_true", help="Run named-source v2 reconciliation"
    )
    args = parser.parse_args()
    output = (
        args.output.resolve()
        if args.output
        else Path(tempfile.mkdtemp(prefix="report-sdk-"))
    )
    output.mkdir(parents=True, exist_ok=True)
    print("Test directory", output, flush=True)
    env = {
        k: v
        for k, v in os.environ.items()
        if k in ("PATH", "HOME", "TMPDIR", "LANG", "USER")
    }
    env.update(DEVDESK_PYTHON=sys.executable, DEVDESK_SDK=str(args.sdk.resolve()))
    for key in ["DEVDESK_TEST_SESSION_COOKIE", "DEVDESK_VERIFY_ACCESS_TOKEN"]:
        os.environ.pop(key, None)
    env["HOME"] = str(output)
    env["DEVDESK_ACCESS_TOKEN"] = secrets.token_hex(32)
    os.environ["DEVDESK_VERIFY_ACCESS_TOKEN"] = env["DEVDESK_ACCESS_TOKEN"]
    source = ROOT / "tests/fixtures/domain-models/report-plan.json"
    if args.multi:
        source = output / "multi.json"
        source.write_text(json.dumps(reconciliation()["plan"]))
    target = output / "report.zip"
    receipt = output / "manifest.json"
    subprocess.run(
        [
            "node",
            str(args.sdk.resolve() / "cli/devdesk-domain.mjs"),
            "build-report",
            str(source),
            "--out",
            str(target),
            "--manifest",
            str(receipt),
        ],
        env=env,
        cwd=output,
        check=True,
    )
    proof = json.loads(receipt.read_text())
    assert proof["archive_sha256"] == digest(target.read_bytes())
    log = output / "host.log"
    with log.open("w") as stream:
        web = ["--web-dir", str(args.web.resolve())] if args.web else []
        host = subprocess.Popen(
            [
                str(args.host.resolve()),
                *web,
                "--data",
                str(output / "data"),
                "--host",
                "127.0.0.1",
                "--port",
                "0",
            ],
            cwd=output,
            env=env,
            stdout=stream,
            stderr=stream,
        )
        try:
            deadline = time.monotonic() + 25
            while host.poll() is None and time.monotonic() < deadline:
                origin = re.search(r"http://127\.0\.0\.1:[1-9]\d*", log.read_text())
                if origin:
                    try:
                        exercise(
                            origin[0], target, proof, output, bool(args.web), args.multi
                        )
                    except urllib.error.HTTPError as failure:
                        raise RuntimeError(failure.read().decode()) from None
                    return
                time.sleep(0.1)
            raise RuntimeError("Host unavailable, see " + str(log))
        finally:
            host.terminate()
            try:
                host.wait(timeout=10)
            except subprocess.TimeoutExpired:
                host.kill()
                host.wait()


if __name__ == "__main__":
    main()
