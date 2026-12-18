"""Probe an upgraded template on a disposable Host with the released SDK's browser trial."""

import argparse
import base64
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from history import read
from history_inputs import mat, request, successor
from upgrade import ROOT, load, sha, write


def main():
    parser = argparse.ArgumentParser()
    for name in ("out", "dist", "h1", "inputs"):
        parser.add_argument("--" + name, type=Path, required=True)
    args = parser.parse_args()
    dist = args.dist.resolve()
    out = args.out.resolve()
    src = args.inputs.resolve()
    (sdk,) = dist.glob("devdesk-domain-sdk-*")
    (web,) = dist.glob("devdesk-core-web-*")
    (host,) = dist.glob("devdesk-core-host-*/devdesk-host")
    load(sdk)
    from verify import compare_expected

    frozen = read(src / "observed.json")
    assert frozen["h1"] == sha(args.h1)
    samples = src / "samples"
    folder = samples / "public"
    for name, digest in frozen["files"].items():
        assert (src / name).resolve().is_relative_to(src) and sha(src / name) == digest
    before = read(args.h1)["decisions"][0]["data"]["plan"]
    after = successor(before, samples)
    out.mkdir(mode=0o700)
    playwright = ROOT / "web/node_modules/playwright/index.mjs"
    binary = subprocess.check_output(
        [
            "node",
            "--input-type=module",
            "-e",
            'import {chromium} from "./web/node_modules/playwright/index.mjs";console.log(chromium.executablePath())',
        ],
        cwd=ROOT,
        text=True,
    ).strip()
    env = {
        "DEVDESK_PYTHON": sys.executable,
        "PATH": os.environ["PATH"],
        "HOME": str(out),
        "LANG": "en_US.UTF-8",
        "DEVDESK_TRIAL_WEB": str(web),
        "DEVDESK_TRIAL_PLAYWRIGHT": str(playwright),
        "DEVDESK_TRIAL_BROWSER_BIN": binary,
        "DEVDESK_TRIAL_ROWS": "500",
    }
    cli = ["node", sdk / "cli/devdesk-domain.mjs"]
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        secret = Path(tmp) / "ephemeral.pem"
        public = out / "trial.pub"
        subprocess.run(
            [*cli, "keygen", "--out-private", secret, "--out-public", public],
            cwd=out,
            env=env,
            check=True,
            capture_output=True,
        )
        for version, plan in enumerate([before, after], 1):
            file = out / f"plan-{version}.json"
            write(file, plan)
            archive = out / f"package-{version}.zip"
            manifest = out / f"manifest-{version}.json"
            args_cli = [
                *cli,
                "build-report",
                file,
                "--out",
                archive,
                "--manifest",
                manifest,
                "--sign-key",
                secret,
                "--key-id",
                "trial",
                "--publisher",
                "Test",
            ]
            if version == 2:
                args_cli.extend(["--previous-archive", out / "package-1.zip"])
            subprocess.run(args_cli, cwd=out, env=env, check=True)
            build = read(manifest)
            assert build["signed"] and build["archive_sha256"] == sha(archive)
    assert build["previous"]["archive_sha256"] == sha(out / "package-1.zip")
    req = request(after, read(folder / "expected.json")["day"], folder)
    payload = {
        **req,
        "host": str(host),
        "manifest": build,
        "archive": str(archive),
        "batch_evidence": True,
        "trust": {
            "publisher": "Test",
            "key_id": "trial",
            "public_key": public.read_text().strip(),
        },
    }
    payload.pop("operation")
    result = subprocess.run(
        [sys.executable, "-E", "-B", sdk / "lib/materials/trial.py"],
        input=json.dumps(payload).encode(),
        capture_output=True,
        cwd=out,
        env=env,
        check=True,
        timeout=320,
    )
    reply = json.loads(result.stdout)
    write(out / "trial.json", reply)
    assert reply["ok"], reply.get("error")
    body = reply["result"]
    assert body["trial"]["signature"] == "trusted"
    assert body["trial"]["input_digests"] == [m["sha256"] for m in req["materials"]]
    content = base64.b64decode(body["output_base64"])
    check = compare_expected(mat(folder / "预期日报.xlsx"), content)
    assert check["verified"] and check["actual_sha256"] == body["sha256"]
    (out / "rendered.xlsx").write_bytes(content)
    web_proof = body["batch_evidence"]["resubmitted"]["web"]
    assert (
        web_proof["retained_revisions"] == [1, 3, 4]
        and web_proof["current_after_rejection"] == 4
    )
    initial, revised, invalid = web_proof["results"]
    assert initial["totals"] == ["3500", "4000"] and revised["totals"] == [
        "3507",
        "4000",
    ]
    assert revised["verified"] and initial["verified"] and "rejected" in invalid
    assert {r["case"] for r in web_proof["rpc_rejections"] if r["outputs"] == 0} == {
        "column",
        "missing",
        "formula",
        "negative",
        "hidden",
        "unit",
        "unpaired",
        "empty",
        "zero",
    }
    write(
        out / "verified.json",
        {
            "host": sha(host),
            "web": sha(web / "sandbox-assets.json"),
            "template": after["output"]["template_sha256"],
            "check": check,
            "browser": web_proof,
        },
    )
    print(
        "PASS issued v2 trial retained template through 500/501-row browser corrections, rejected next version"
    )


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    os.umask(0o077)
    main()
