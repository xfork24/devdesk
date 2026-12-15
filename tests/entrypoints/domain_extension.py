"""Install, upgrade, reject a stale successor, and roll back an isolated domain."""

import argparse
import base64
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "sdk/domain/lib/materials"))
from inputs import Invalid
from trial import isolated_host


def build(*args):
    subprocess.run(
        ["node", ROOT / "sdk/domain/cli/devdesk-domain.mjs", *args],
        check=True,
        env={**os.environ, "DEVDESK_PYTHON": sys.executable},
        stdout=subprocess.PIPE,
    )


def exercise(client, work, intake):
    def install(path):
        encoded = base64.b64encode(path.read_bytes()).decode()
        review = client.call("domain.review", archive=encoded)
        return client.call(
            "domain.install",
            archive=encoded,
            approved_review_digest=review["review_digest"],
        )["digest"]

    def activate(digest):
        return client.call(
            "domain.activate",
            digest=digest,
            epoch=client.call("query.domain.active")["epoch"],
        )["epoch"]

    packages = ROOT / "tests/fixtures"
    private = work / "fixture.pem"
    public = work / "fixture.pub"
    build("keygen", "--out-private", private, "--out-public", public)
    client.call(
        "domain.trust.add",
        key_id="extension-fixture",
        publisher="Extension tests",
        public_key=public.read_text().strip(),
    )
    intake_epoch = activate(install(intake))
    source = work / "source"
    model = json.loads((packages / "domain-models/production.json").read_text())
    # This exercise targets the Host's catalog and activation boundary.
    # The browser integration test covers the Docker worker variant.
    del model["workers"]
    flow = model["workflows"]["print"]
    flow["steps"] = flow["steps"][:1]
    flow["steps"][0].pop("evidence")
    flow["result"] = "review"
    model["workflows"]["check"] = {**model["workflows"]["print"], "name": "复核"}
    (work / "model.json").write_text(json.dumps(model))
    build(
        "compile-model",
        work / "model.json",
        "--workbench",
        packages / "domain-teams/production-workbench.json",
        "--out",
        source,
    )
    path = source / "domain.json"
    manifest = json.loads(path.read_text())
    spec = manifest["workbench"]
    spec["source"] = {
        "repository": "example/production",
        "commit": "f" * 40,
        "package_path": ".",
        "engineering": "fixture-project",
        "blueprint": json.loads(
            (packages / "domain-teams/production.json").read_text()
        ),
        "confirmation": "fixture",
    }
    spec["businesses"] = [
        {"id": "overview", "label": "制版", "workflows": ["production.print:1"]}
    ]

    def package(version):
        manifest["version"] = version
        path.write_text(json.dumps(manifest))
        archive = work / (version + ".zip")
        build(
            "build",
            source,
            "--out",
            archive,
            "--sign-key",
            private,
            "--key-id",
            "extension-fixture",
            "--publisher",
            "Extension tests",
        )
        return install(archive)

    def baseline(digest):
        return client.call(
            "query.domain.extension_targets",
            domain_id="domain-onboarding",
            epoch=intake_epoch,
            target_digest=digest,
        )

    old = package("1.0.0")
    epoch = activate(old)
    project = client.call(
        "domain.project.create",
        domain_id="production",
        epoch=epoch,
        title="原业务",
        command_id=uuid4().hex,
    )["id"]
    info = baseline(old)
    assert info["source"] == spec["source"] and info["active"]
    assert info["businesses"][0]["id"] == "overview"
    assert all(set(row) == {"type", "id", "name"} for row in info["catalog"])
    spec["businesses"].append(
        {
            "id": "proof",
            "label": "复核",
            "entry": "ui/web/proof.mjs",
            "export": "Proof",
            "workflows": ["production.print:1", "production.check:1"],
        }
    )
    (source / "ui/web/proof.mjs").write_text("export function Proof(){return null}")
    spec["upgrade"] = {"digest": old, "business": "proof"}
    new = package("1.1.0")
    stale = package("1.2.0")
    epoch = activate(new)
    assert not baseline(old)["active"]
    assert (
        baseline(new)["businesses"][1]["workflows"]
        == spec["businesses"][1]["workflows"]
    )
    try:
        activate(stale)
    except Invalid as error:
        assert "升级基线" in str(error), error
    else:
        raise AssertionError("stale release was accepted")
    for expected in [new, old]:
        if expected == old:
            epoch = activate(old)
        assert baseline(expected)["active"]
        workspace = client.call(
            "query.workspace",
            domain_id="production",
            project_id=project,
            domain_epoch=epoch,
        )
        assert workspace["active_project"]["id"] == project
    print(
        "PASS public baseline, two business tabs, stale update protection and rollback",
        project,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--archive", type=Path, required=True)
    opts = parser.parse_args()
    with (
        tempfile.TemporaryDirectory() as tmp,
        isolated_host(opts.host.resolve()) as host,
    ):
        exercise(host, Path(tmp), opts.archive.resolve())
