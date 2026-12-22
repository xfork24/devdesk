"""P4/P5 technical checks on a fresh Host. Never supplies an H1/H2/H3 receipt."""

import argparse
import base64
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from uuid import uuid4
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[2]
SDK = Path(os.environ.get("DEVDESK_SDK", ROOT / "sdk/domain"))
sys.path.insert(0, str(SDK / "lib/materials"))
from domain_trial import run
from inputs import Invalid, digest
from trial import isolated_host

DOMAIN = "records-check"
MAIN = DOMAIN + ".echo"
EXTRA = DOMAIN + ".length"


def cli(*args, reject=False):
    process = subprocess.run(
        ["node", SDK / "cli/devdesk-domain.mjs", *args],
        env={**os.environ, "DEVDESK_PYTHON": sys.executable},
        text=True,
        capture_output=True,
        check=False,
    )
    assert (process.returncode != 0) == reject, (args, process.stdout, process.stderr)
    return process


def schema(key, kind="string"):
    return {
        "type": "object",
        "properties": {key: {"type": kind}},
        "required": [key],
        "additionalProperties": False,
    }


def spec(name):
    return {
        "id": name,
        "version": 1,
        "title": "记录验证",
        "modes": ["none"],
        "input_schema": schema("name"),
        "output_schema": schema("length", "integer")
        if name == EXTRA
        else schema("label"),
    }


def model():
    return {
        "kind": "service",
        "schema_version": 1,
        "domain": {"id": DOMAIN, "version": "1.0.0", "revision": 1},
        "business": {"id": "echo", "title": "记录回执"},
        "service": spec(MAIN),
        "nonempty": ["name"],
        "mapping": {"label": "name"},
        "file": "receipt.json",
        "example": {"name": "Trial"},
    }


def expected(value):
    payload = json.dumps({"label": value}, separators=(",", ":")).encode()
    return {"label": value, "detail": {"$sha256": digest(payload)}}


def cases(version):
    target = EXTRA if version == 2 else MAIN

    def outcome(value):
        if target == EXTRA:
            return {"length": len(value)}
        return expected(value.upper() if version == 3 else value)

    submitted = []
    for kind, value in (
        ("positive", "example"),
        ("negative", " "),
        ("holdout", "private"),
    ):
        submitted.append(
            {
                "kind": kind,
                "input": {"name": value},
                "expected": {} if kind == "negative" else outcome(value),
                "reason": "不能为空" if kind == "negative" else "",
            }
        )
    if version > 1:
        submitted.append(
            {
                "kind": "regression",
                "input": {"name": "old"},
                "expected": expected("old") if version == 2 else {"length": 3},
                "entry": {
                    "service": MAIN if version == 2 else EXTRA,
                    "version": 1,
                    "result_fields": ["label", "detail"]
                    if version == 2
                    else ["length"],
                },
            }
        )
    if version == 3:
        submitted.append(
            {
                "kind": "regression",
                "input": {"name": "FIXED"},
                "expected": expected("FIXED"),
            }
        )
    return {
        "kind": "service",
        "business_id": target.split(".")[1],
        "service": target,
        "version": 1,
        "pilot": {"source": "test", "subject": "pilot", "ttl_seconds": 1800},
        "rollback_on_failure": True,
        "first": {"input": {"name": "first"}, "expected": outcome("first")},
        "result_fields": list(outcome("example")),
        "cases": submitted,
    }


def write(path, value):
    path.write_text(json.dumps(value))
    return path


def build(work):
    key = work / "secret.pem"
    cli("keygen", "--out-private", key, "--out-public", work / "key.pub")
    source = work / "source-1"
    cli("compile-model", write(work / "model.json", model()), "--out", source)
    cli("test", source)
    for field, value in (
        ("materials", ["recognize"]),
        ("input_schema", {"$file": "../model.json"}),
        ("modes", ["interactive"]),
    ):
        invalid = model()
        invalid["service"][field] = value
        cli(
            "compile-model",
            write(work / "invalid.json", invalid),
            "--out",
            work / "invalid",
            reject=True,
        )
    page = work / "validation"
    cli(
        "compile-model",
        write(work / "page.json", {**model(), "frontend": "internal"}),
        "--out",
        page,
    )
    ui = json.loads((page / "domain.json").read_text())
    # The platform provides the page; a package carries none.
    assert "entry" not in ui["businesses"][0] and "ui" not in ui
    archives = []
    for version in range(1, 4):
        if version > 1:
            previous = archives[-1]
            target = EXTRA if version == 2 else MAIN
            short = target.split(".")[1]
            patch = {
                "domain": DOMAIN,
                "version": "1.0.0",  # Distinct builds are identified by digest, even within one release.
                "digest": digest(previous.read_bytes()),
                "intent": "extend" if version == 2 else "modify",
                "business": {
                    "id": target.split(".")[1],
                    "title": "额外记录" if version == 2 else "记录回执",
                    "services": [{"id": target, "version": 1}],
                },
                "services": [{**spec(target), "handler": target + ".process"}],
                # A v3 package takes each service's source from its own directory.
                "modules": [f"services/{short}/src/handler.mjs"],
            }
            module = work / "services" / short / "src" / "handler.mjs"
            module.parent.mkdir(parents=True, exist_ok=True)
            if version == 2:
                program = (
                    "function process({input}) {\n"
                    "  return {state:null,effect:input.name.trim()?"
                    "{kind:'complete',files:[],result:{length:input.name.length}}:"
                    "{kind:'fail',code:'empty',message:'不能为空'}};\n"
                    "}\n"
                    f'export const handlers = {{"{EXTRA}.process": process}};\n'
                )
            else:
                original = (source / f"services/{short}/src/handler.mjs").read_text()
                program = original.replace(
                    "[out,input[key]]", "[out,input[key].toUpperCase()]"
                )
                assert program != original, "the echo handler no longer maps input[key]"
            module.write_text(program)
            output = work / f"source-{version}"

            def extend(delta, reject, source=source, previous=previous, output=output):
                cli(
                    "extend-team",
                    source,
                    "--patch",
                    write(work / "patch.json", delta),
                    "--baseline-package",
                    previous,
                    "--out",
                    output,
                    reject=reject,
                )

            extend({**patch, "digest": "0" * 64}, True)
            extend({**patch, "intent": "modify" if version == 2 else "extend"}, True)
            # A delta may write only the directories of the services it lists.
            other = "echo" if version == 2 else "length"
            extend({**patch, "modules": [f"services/{other}/src/handler.mjs"]}, True)
            # v3 packages no longer take a whole replacement worker.
            extend({**patch, "runtime": {"entry": "runtime/worker.mjs", "handlers": {}}}, True)
            if version == 3:
                bad = {**patch["services"][0], "modes": ["interactive"]}
                extend({**patch, "services": [bad]}, True)
            extend(patch, False)
            source = output
        archive = work / f"v{version}.zip"
        cli(
            "build",
            source,
            "--out",
            archive,
            "--sign-key",
            key,
            "--key-id",
            "service-test",
            "--publisher",
            "Service test",
        )
        with ZipFile(archive) as zip_file:
            manifest = json.loads(zip_file.read("manifest.json"))
            assert manifest["version"] == "1.0.0"
            assert "ui" not in manifest and "domain.sig.json" in zip_file.namelist()
            assert len(manifest["services"]) == (1 if version == 1 else 2)
        archives.append(archive)
    return archives


def transitions(host, work, archives):
    with isolated_host(host) as client:
        client.call(
            "domain.trust.add",
            key_id="service-test",
            publisher="Service test",
            public_key=(work / "key.pub").read_text().strip(),
        )
        identities = []
        for archive in archives:
            encoded = base64.b64encode(archive.read_bytes()).decode()
            review = client.call("domain.review", archive=encoded)
            assert review["signature"]["status"] == "trusted"
            receipt = client.call(
                "domain.install",
                archive=encoded,
                approved_review_digest=review["review_digest"],
            )
            identities.append(receipt["digest"])

        def activate(package):
            epoch = client.call("query.domain.active", domain_id=DOMAIN)["epoch"]
            return client.call("domain.activate", digest=package, epoch=epoch)["epoch"]

        first = activate(identities[0])
        project = client.call(
            "domain.project.create",
            domain_id=DOMAIN,
            epoch=first,
            title="Upgrade",
            command_id=uuid4().hex,
        )["id"]
        # Activation does not check the upgrade baseline digest: that guard was removed in
        # 690b8ceb and is deliberately not restored (docs/cleanup-audit.md), so skipping
        # from v1 straight to v3 is not asserted to fail here.
        epochs = [first]
        for package, count in [
            (identities[1], 2),
            (identities[2], 2),
            (identities[1], 2),
            (identities[0], 1),
        ]:
            epochs.append(activate(package))
            assert (
                len(client.call("service.list", project_id=project)["items"]) == count
            )
        assert epochs == sorted(set(epochs))
        return epochs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path)
    parser.add_argument("--out", type=Path)
    parser.add_argument("--sdk-only", action="store_true")
    args = parser.parse_args()
    if not args.sdk_only and not args.host:
        parser.error("--host required unless --sdk-only")
    with tempfile.TemporaryDirectory(prefix="service-upgrade-") as directory:
        work = Path(directory)
        archives = build(work)
        if args.sdk_only:
            print(
                "PASS SDK create, extend, modify, incompatible and stale changes rejected"
            )
            return
        host = args.host.resolve()
        report = {"epochs": transitions(host, work, archives), "trials": []}
        for version, archive in enumerate(archives, 1):
            where = work / f"trial-{version}"
            where.mkdir()
            copy = where / "service.zip"
            copy.write_bytes(archive.read_bytes())
            request = {
                "archive": copy,
                "domain": DOMAIN,
                "host": host,
                "verification": cases(version),
                "capture": True,
            }
            evidence = run(request)["trial"]
            assert evidence["digest"] == digest(copy.read_bytes())
            assert len({r["request_id"] for r in evidence["cases"]}) == len(
                cases(version)["cases"]
            )
            report["trials"].append(evidence)
        request["verification"]["cases"][0]["expected"]["label"] = "wrong"
        request["capture"] = False
        try:
            run(request)
        except Invalid as exc:
            assert "预期" in str(exc), exc.details
        else:
            raise AssertionError("mismatched outcome accepted")
        if args.out:
            args.out.mkdir(parents=True, exist_ok=True)
            write(args.out / "trials.json", report)
        print(
            "PASS P4/P5 isolated service trials and package transitions",
            report["epochs"],
        )


if __name__ == "__main__":
    main()
