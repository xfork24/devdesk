"""Verify the synthetic PR before signing it. Never submit the preview build to the trial."""

import base64
import hashlib
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path
from uuid import uuid4

from candidate_check import examples
from intake import ROOT, check_excel, write
from release_smoke import create_host
from report_samples import generator


def main():
    if not __debug__:
        raise RuntimeError("Assertions required")
    os.umask(0o077)
    out = ROOT / "target/domain-onboarding/joint-live"
    repo = out / "loopback/trial.git"
    assert repo.resolve() == repo and out.stat().st_mode & 0o077 == 0
    proof = json.loads((out / "candidate-proof.json").read_text())
    merge = proof["instances"][0]
    sha = merge["candidate"]
    assert re.fullmatch("[0-9a-f]{40}", sha)
    number = merge["pull_number"]
    pr = json.loads((out / "pulls.json").read_text())["pulls"][number - 1]
    assert pr["base"]["ref"] == "main" and pr["head"]["sha"] == sha and not pr["merged"]

    def git(*args):
        return subprocess.check_output(["git", "-C", repo, *args])

    assert git("rev-parse", "main").decode().strip() == pr["base"]["sha"]
    names = git("diff", "--name-only", "main", sha).decode().splitlines()
    assert sorted(names) == [
        "tests/labour.test.mjs",
        "tests/quantity.test.mjs",
        "ui/web/labour.mjs",
        "ui/web/quantity.mjs",
    ]
    destination = out / ("preview-" + sha)
    destination.mkdir(mode=0o700, exist_ok=True)
    sdk = ROOT / "sdk/domain/cli/devdesk-domain.mjs"
    with tempfile.TemporaryDirectory(prefix="merge-preview-") as temp:
        directory = Path(temp)
        checkout = directory / "source"
        checkout.mkdir()
        subprocess.run(
            ["tar", "-xf", "-", "-C", checkout], input=git("archive", sha), check=True
        )
        for name in names:
            assert (checkout / name).read_bytes() == git("show", sha + ":" + name)
        subprocess.run(
            [
                "node",
                "--input-type=module",
                "-e",
                """
        import assert from "node:assert/strict";
        import {quantityHint} from "./ui/web/quantity.mjs";
        import {labourHint} from "./ui/web/labour.mjs";
        for(const [fn,category,unit] of [[quantityHint,"工程量","m3"],[labourHint,"人工","h"]]){
            for(const input of [undefined,null,{},[],42,true,false,""," \t　 "])
                assert.equal(fn(input),"请上传"+category+"表（单位 "+unit+"）");
            assert.equal(fn("　现场 Crew  A.XLSX  "),category+"表：现场 Crew  A.XLSX");
        }
        """,
            ],
            cwd=checkout,
            check=True,
        )
        subprocess.run(
            ["node", sdk, "keygen"],
            cwd=directory,
            check=True,
            stdout=subprocess.DEVNULL,
        )
        archive = destination / "premerge-only.zip"
        subprocess.run(
            [
                "node",
                sdk,
                "build",
                ".",
                "--sign-key",
                directory / "publisher.ed25519.pem",
                "--key-id",
                "preview-only",
                "--publisher",
                "construction-daily",
                "--out",
                archive,
            ],
            cwd=checkout,
            check=True,
        )
        raw = archive.read_bytes()
        digest = hashlib.sha256(raw).hexdigest()
        body = base64.b64encode(raw).decode()
        with create_host(
            directory,
            ROOT / "target/debug/devdesk-host",
            ROOT / "web/dist/core",
        ) as (host, token):
            host.call(
                "domain.trust.add",
                key_id="preview-only",
                publisher="construction-daily",
                public_key=(directory / "publisher.ed25519.pub").read_text().strip(),
            )
            review = host.call("domain.review", archive=body)
            assert review["signature"]["status"] == "trusted"
            installed = host.call(
                "domain.install",
                archive=body,
                approved_review_digest=review["review_digest"],
            )
            assert installed["digest"] == digest
            epoch = host.call(
                "domain.activate",
                digest=digest,
                epoch=host.call("query.domain.active")["epoch"],
            )["epoch"]
            project = host.call(
                "domain.project.create",
                epoch=epoch,
                title="Isolated merge preview",
                command_id=uuid4().hex,
            )["id"]
            scope = {"project_id": project, "domain_epoch": epoch}
            active = host.call("query.workspace", **scope)["active_project"]
            defaults = host.call("query.domain.active", domain_id="construction-daily")[
                "defaults"
            ]
            host.call(
                "project.configuration.update",
                **scope,
                target=project,
                command_id=uuid4().hex,
                expected_revision=active["revision"],
                payload={
                    k: defaults[k]
                    for k in ("standard_ref", "workflow_ref", "orchestration")
                }
                | {"role_agent_bindings": defaults.get("role_agent_bindings", {})},
            )
            kind, case = next(examples())
            generator.create_case(destination, kind, case)
            folder = destination / kind
            subprocess.run(
                [
                    "node",
                    ROOT / "tests/entrypoints/report_browser.mjs",
                    host.origin,
                    project,
                    folder,
                    case[0],
                    "repeat",
                    "hints",
                ],
                env={**os.environ, "DEVDESK_VERIFY_ACCESS_TOKEN": token},
                timeout=210,
                check=True,
            )
            receipt = json.loads((folder / "receipt.json").read_text())
            labels = json.loads((folder / "upload-labels.json").read_text())
            assert len(receipt["starts"]) == 1 and len(labels) == 4
            check_excel(
                (folder / "rendered.xlsx").read_bytes(),
                receipt["reference"]["sha256"],
                folder,
            )
            write(
                destination / "verified.json",
                {
                    "request": proof["request"],
                    "candidate": sha,
                    "changed": names,
                    "preview": digest,
                    "labels": labels,
                    "receipt": receipt,
                    "edge_checks": 20,
                    "totals": case[4],
                    "post_merge_handoff": False,
                },
            )
            print("Verified premerge only", sha, labels, case[4])


if __name__ == "__main__":
    main()
