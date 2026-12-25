"""Exercise a standalone report SDK against disposable loopback Host projects.

Only the outer stage uses the repository's synthetic fixture generator. The
inner stage is copied outside the tree and executed by a fresh locked venv.
"""

import argparse
import base64
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
from copy import deepcopy
from pathlib import Path
from uuid import uuid4
from zipfile import ZIP_DEFLATED, ZipFile

WORK = Path.cwd()
PREFIX = "construction-daily"
WORKFLOW = PREFIX + ".generate:1"
BATCH = PREFIX + ".batch:1"
TOOL = "builtin-tool-material-process:5"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def write(name, data):
    Path(name).write_text(json.dumps(data, ensure_ascii=False, indent=2))


def stage(host, archive):
    from report_materials import ROOT, Reports, excel

    batch = Reports()
    batch.setUp()
    parent = ROOT / "target/domain-onboarding/a19-20"
    parent.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(prefix="devdesk-admission-") as scratch:
        root = Path(scratch)
        keep = Path(tempfile.mkdtemp(dir=parent, prefix="admission-"))
        print(keep, flush=True)
        expected = Path(str(archive) + ".sha256").read_text().split()[0]
        assert digest(archive.read_bytes()) == expected
        with tarfile.open(archive) as bundle:
            bundle.extractall(root, filter="data")
        (sdk,) = root.glob("devdesk-domain-sdk-*")
        sdk.rename(root / "sdk")
        shutil.copy2(host, root / "host")
        shutil.copy2(__file__, root / "probe.py")
        os.chdir(root)
        write("payload.json", batch.request)
        write(
            "template.json",
            excel("日报", [[batch.day], batch.plan["output"]["columns"]]),
        )
        write("plan.json", batch.plan)
        write(
            "inputs.json",
            {
                "archive": archive.name,
                "sdk_sha256": expected,
                "host_sha256": digest(Path("host").read_bytes()),
                "requirements": digest(Path("sdk/requirements.txt").read_bytes()),
            },
        )
        try:
            subprocess.run(["uv", "venv", "--python", "3.12", "venv"], check=True)
            python = root / "venv/bin/python"
            subprocess.run(
                [
                    "uv",
                    "pip",
                    "install",
                    "--require-hashes",
                    "--python",
                    python,
                    "-r",
                    "sdk/requirements.txt",
                ],
                check=True,
            )
            env = {
                "PATH": os.environ["PATH"],
                "HOME": str(root),
                "TMPDIR": str(root),
                "LANG": "en_US.UTF-8",
                "DEVDESK_PYTHON": str(python),
                "DEVDESK_SDK": str(root / "sdk"),
            }
            subprocess.run(
                [python, "-I", "-B", "probe.py", "--isolated"], check=True, env=env
            )
        finally:
            os.chdir(WORK)
            for item in root.iterdir():
                if item.suffix in [".zip", ".json", ".log", ".xlsx"]:
                    shutil.copy2(item, keep / item.name)


def profile(case):
    # Negative packages are independent replacements. Refresh the ZIP digests
    # so they reach semantic validation, not a file integrity rejection.
    with ZipFile("baseline.zip") as source:
        contents = {n: source.read(n) for n in source.namelist()}
    manifest = json.loads(contents.pop("manifest.json"))
    documents = {n: json.loads(b) for n, b in contents.items() if n.endswith(".json")}
    types = documents["configurations/manifest.json"]["types"]
    defaults = documents["configurations/defaults.json"]
    request = documents["configurations/entity-types/model.json"][BATCH]
    workflow = documents["configurations/workflow/construction-daily.generate-v1.json"][
        "data"
    ]
    executor = workflow["steps"][0]["executor"]
    refs = documents["configurations/usage.json"]["references"]
    if case in ["missing_standard", "missing_standard_definition", "legacy"]:
        if case != "missing_standard_definition":
            defaults.pop("standard_ref")
        if case == "legacy":
            defaults.pop("authoring")
        path = "configurations/" + types["standard"].pop()
        documents.pop(path)
        del contents[path]
    elif case == "missing_entity_binding":
        request["workflows"].pop(WORKFLOW)
    elif case == "missing_submission":
        request["workflows"][WORKFLOW].pop("outputs")
        request["workflows"][WORKFLOW].pop("owner_relations")
    elif case == "missing_input":
        workflow["inputs"].pop("request")
        refs.pop(PREFIX + ".submission:1")
    elif case == "missing_tool":
        executor.pop("tool_ref")
    elif case == "bad_tool_revision":
        executor["tool_ref"] = "builtin-tool-material-process:999"
        refs[executor["tool_ref"]] = refs.pop(TOOL)
    elif case == "missing_handler":
        manifest["requires"]["handlers"].remove("material.process")
    elif case == "bad_protocol":
        # requires.host is legacy metadata. The Host checks domain_protocol.
        manifest["domain_protocol"] = 999
    elif case == "bad_extension":
        manifest["requires"]["extensions"] = ["core.workspace/999"]
    elif case == "external":
        manifest["requires"]["extensions"] = ["probe.daily/1"]
    else:
        raise ValueError(case)
    for file, data in documents.items():
        if data != json.loads(contents[file]):
            contents[file] = (
                json.dumps(data, ensure_ascii=False, indent=2).encode() + b"\n"
            )
    manifest["files"] = {n: digest(b) for n, b in contents.items()}
    path = Path(case + ".zip")
    with ZipFile(path, "w", compression=ZIP_DEFLATED) as out:
        for n, b in contents.items():
            out.writestr(n, b)
        out.writestr("manifest.json", json.dumps(manifest, ensure_ascii=False))
    return path


def install(client, path, payload):
    archive = base64.b64encode(path.read_bytes()).decode()
    review = client.call("domain.review", archive=archive)
    installed = client.call(
        "domain.install",
        archive=archive,
        approved_review_digest=review["review_digest"],
    )
    epoch = client.call("query.domain.active")["epoch"]
    active = client.call("domain.activate", epoch=epoch, digest=installed["digest"])
    epoch = active["epoch"]
    project = client.call(
        "domain.project.create", epoch=epoch, title="Probe", command_id=uuid4().hex
    )["id"]
    scope = {"project_id": project, "domain_epoch": epoch}
    current = client.call("query.workspace", **scope)["active_project"]
    selection = {
        k: v
        for k, v in active["defaults"].items()
        if k in ["workflow_ref", "standard_ref", "orchestration"]
    }
    selection["role_agent_bindings"] = {}
    client.call(
        "project.configuration.update",
        **scope,
        target=project,
        command_id=uuid4().hex,
        expected_revision=current["revision"],
        payload=selection,
    )
    inputs = [client.upload(scope, item, "input") for item in payload["materials"]]
    owner = {"project_id": project, "epoch": epoch, "entity_id": str(uuid4())}
    row = client.call(
        "domain.entity.put",
        **owner,
        type_ref=BATCH,
        command_id=uuid4().hex,
        expected_revision=0,
        data={"materials": inputs, "revision": 1, "day": payload["day"]},
    )
    config = client.call(
        "query.work_configuration", **scope, owner_id=row["id"], view="start"
    )["configuration"]
    root = client.call(
        "domain.workflow.start",
        **owner,
        command_id=uuid4().hex,
        expected_revision=row["revision"],
        work_configuration_ref=config["id"],
    )["execution_id"]
    until = time.monotonic() + 15
    while time.monotonic() < until:
        view = client.call(
            "query.domain.workflow", epoch=epoch, project_id=project, execution_id=root
        )
        state = view["record"]["data"]["status"]
        if state in ["failed", "completed", "needs_reconciliation", "cancelled"]:
            items = client.call(
                "query.domain.entities",
                epoch=epoch,
                project_id=project,
                types=[PREFIX + ".workbook:1"],
            )["records"]
            return {"status": state, "root": root, "workbooks": len(items)}
        time.sleep(0.2)
    return {"status": "timeout", "root": root}


def check_dependencies(cli, snapshot, payload):
    diagnostics = {}
    # Re-pin each altered target catalog. A stale hash alone would exercise
    # digest checking without verifying tool availability or API versions.
    for case in [
        "previous_definition",
        "missing_definition",
        "disabled_extension",
        "changed_extension",
        "changed_tool_contract",
        "changed_tool_revision",
    ]:
        target = deepcopy(snapshot)
        del target["capabilities_sha256"]
        if case == "previous_definition":
            del target["tools"][TOOL]
        elif case == "missing_definition":
            for reference in list(target["tools"]):
                if reference.startswith("builtin-tool-material-process:"):
                    del target["tools"][reference]
        elif case == "disabled_extension":
            target["extensions"][0]["enabled"] = False
        elif case == "changed_extension":
            target["extensions"][0]["version"] += 1
        elif case == "changed_tool_contract":
            target["tools"][TOOL]["input_schema"] = {"type": "object"}
        elif case == "changed_tool_revision":
            target["tools"]["builtin-tool-material-process:999"] = target["tools"].pop(
                TOOL
            )
        pin = digest(
            json.dumps(
                target, sort_keys=True, ensure_ascii=False, separators=(",", ":")
            ).encode()
        )
        target["capabilities_sha256"] = pin
        write(case + ".json", target)
        candidate = Path(case + ".zip")
        run = subprocess.run(
            [
                *cli,
                "build-report",
                "plan.json",
                "--capabilities",
                case + ".json",
                "--capabilities-sha256",
                pin,
                "--out",
                candidate,
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        if case == "previous_definition":
            assert run.returncode == 0, run.stderr
            with ZipFile(candidate) as package:
                flow = json.loads(package.read("configurations/workflow/construction-daily.generate-v1.json"))
                assert flow["data"]["steps"][0]["executor"]["tool_ref"] == "builtin-tool-material-process:4"
            continue
        assert run.returncode and not candidate.exists(), case
        reason = (run.stderr or run.stdout).strip()
        print(case, reason, flush=True)
        assert reason and "快照缺少外部确认摘要" not in reason
        diagnostics[case] = reason
    template = json.loads(Path("template.json").read_text())
    request = deepcopy(payload)
    request["plan"]["output"].update(template_sha256=template["sha256"], capacity=1)
    request["materials"].append(template)
    write("example.json", request)
    valid = json.loads(
        subprocess.check_output([*cli, "process-materials", "example.json"])
    )
    assert valid["samples"][0]["values"][-1] == "2.50"
    request["plan"]["output"]["template_sha256"] = "0" * 64
    write("wrong-template.json", request)
    large = Path("oversize-template.xlsx")
    try:
        with large.open("wb") as stream:
            stream.truncate(64 * 1024 * 1024 + 1)
        request["materials"][-1] = {
            "name": large.name,
            "sha256": "0" * 64,
            "path": str(large),
        }
        write("oversize.json", request)
        for name, reason in [
            ("wrong-template", "模板版本不符"),
            ("oversize", "超过 64 MiB"),
        ]:
            run = subprocess.run(
                [*cli, "process-materials", name + ".json"],
                capture_output=True,
                text=True,
                check=False,
            )
            message = (run.stderr or run.stdout).strip()
            assert run.returncode and reason in message, message
            diagnostics[name] = message
    finally:
        large.unlink(missing_ok=True)
    write("dependency-errors.json", diagnostics)


def external_extension(client):
    """A local descriptor-only fixture uses the default restricted profile."""
    path = WORK / "extension"
    path.mkdir()
    binary = path / "extension"
    source = r"""
#include <stdio.h>
#include <string.h>
int main(void) {
    char line[8192];
    while (fgets(line,sizeof(line),stdin)) {
        char *start = strstr(line,"\"id\":\"");
        if (!start || !strstr(line,"extension.describe")) return 1;
        start += 6;
        char *end = strchr(start,'"');
        if (!end) return 1;
        *end=0;
        printf("{\"jsonrpc\":\"2.0\",\"id\":\"%s\",\"result\":"
               "{\"id\":\"probe.daily\",\"version\":1,\"handlers\":[],"
               "\"rpc_methods\":[\"probe.daily.check\"]}}\n", start);
        fflush(stdout);
    }
    return 0;
}
"""
    subprocess.run(
        ["cc", "-x", "c", "-", "-o", binary], input=source, text=True, check=True
    )
    write(
        path / "extension.json",
        {
            "format": 1,
            "id": "probe.daily",
            "version": 1,
            "executable": "extension",
            "executable_sha256": digest(binary.read_bytes()),
            "rpc_methods": ["probe.daily.check"],
        },
    )
    review = client.call("extension.external.review", dir=str(path))
    registered = client.call(
        "extension.external.register",
        dir=str(path),
        approved_review_digest=review["review_digest"],
        require_trusted_signature=False,
    )
    blob = base64.b64encode(profile("external").read_bytes()).decode()
    approved = client.call("domain.review", archive=blob)["review_digest"]
    removed = client.call("extension.external.unregister", id="probe.daily")
    assert removed["unregistered"]
    rejection = reject_install(client, blob, approved)
    assert (
        rejection["code"] == "extension_unavailable"
        and "probe.daily/1" in rejection["message"]
    )
    write(
        "external.json",
        {
            "registered": registered,
            "approved": approved,
            "removed": removed,
            "rejected": rejection,
        },
    )
    print("external", rejection, flush=True)


def reject_install(client, archive, approved):
    from trial import Invalid

    try:
        client.call("domain.install", archive=archive, approved_review_digest=approved)
    except Invalid as error:
        return error.details
    raise AssertionError("Invalid archive was installed")


def execute():
    assert (WORK / "sdk").samefile(os.environ["DEVDESK_SDK"])
    sys.path.insert(0, str(WORK / "sdk/lib/materials"))
    from trial import Invalid, isolated_host, trial

    host = WORK / "host"
    cli = ["node", "sdk/cli/devdesk-domain.mjs"]
    catalog = subprocess.check_output([host, "capabilities", "--describe"])
    Path("target.json").write_bytes(catalog)
    snapshot = json.loads(
        subprocess.check_output([*cli, "discover", "--catalog", "target.json"])
    )
    write("caps.json", snapshot)
    build = [
        *cli,
        "build-report",
        "plan.json",
        "--capabilities",
        "caps.json",
        "--capabilities-sha256",
        snapshot["capabilities_sha256"],
    ]
    subprocess.run(
        [*build, "--out", "baseline.zip", "--manifest", "baseline.json"], check=True
    )
    payload = json.loads(Path("payload.json").read_text())
    check_dependencies(cli, snapshot, payload)
    with isolated_host(host) as client:
        external_extension(client)
    result = {}
    for case in [
        "missing_standard",
        "missing_standard_definition",
        "missing_entity_binding",
        "missing_submission",
        "missing_input",
        "missing_tool",
        "bad_tool_revision",
        "missing_handler",
        "bad_protocol",
        "bad_extension",
    ]:
        path = profile(case)
        with isolated_host(host) as client:
            try:
                verdict = install(client, path, payload)
            except Invalid as exc:
                verdict = {"rejected": exc.details}
                # The real install path must repeat validation. A mismatched
                # review digest alone would be an inadequate reason to pass.
                blob = base64.b64encode(path.read_bytes()).decode()
                verdict["installation"] = reject_install(client, blob, "0" * 64)
                assert verdict["installation"]["code"] == exc.details["code"]
                assert verdict["installation"]["message"] == exc.details["message"]
            result[case] = verdict
            print(case, verdict, flush=True)
            write("cases.json", result)
    with isolated_host(host) as client:
        legacy = install(client, profile("legacy"), payload)
        write("legacy.json", legacy)
        assert legacy["status"] == "completed" and legacy["workbooks"] == 1
    subprocess.run([*build, "--mode", "agent_auto", "--out", "dynamic.zip"], check=True)
    with isolated_host(host) as client:
        binary = base64.b64encode(Path("dynamic.zip").read_bytes()).decode()
        review = client.call("domain.review", archive=binary)
        kept = client.call(
            "domain.install",
            archive=binary,
            approved_review_digest=review["review_digest"],
        )
        write("dynamic.json", kept)
    with isolated_host(host) as client:
        request = {
            **payload,
            "archive": str(WORK / "baseline.zip"),
            "manifest": json.loads(Path("baseline.json").read_text()),
        }
        lock = Path("sdk/lib/materials/requirements.txt")
        original = lock.read_bytes()
        try:
            lock.write_bytes(original + b"\n# Simulate deployment drift\n")
            try:
                trial(client, request)
            except Invalid as error:
                assert error.details["code"] == "trial_drift"
                assert error.details["location"] == "requirements.txt"
                write("changed-lock.json", error.details)
            else:
                raise AssertionError("Unsealed dependency lock was accepted")
        finally:
            lock.write_bytes(original)
        valid = trial(client, request)
        data = base64.b64decode(valid.pop("output_base64"))
        Path("rendered.xlsx").write_bytes(data)
        assert valid["sha256"] == digest(data)
        write("control.json", valid)
    print("control", valid["trial"]["execution_id"], flush=True)
    for case, verdict in result.items():
        assert verdict.get("rejected", {}).get("location") == "domain.review", (
            case,
            verdict,
        )
    print("PASS", flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Evidence checks require assertions")
    if sys.argv[1:] == ["--isolated"]:
        execute()
    else:
        parser = argparse.ArgumentParser()
        parser.add_argument("--host", type=Path, required=True)
        parser.add_argument("--sdk-archive", type=Path, required=True)
        args = parser.parse_args()
        stage(args.host.resolve(), args.sdk_archive.resolve())
