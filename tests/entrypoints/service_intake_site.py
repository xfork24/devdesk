"""Use the report website for the two interactive production intake contracts."""

import argparse
import json
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "support"))
from operator_site import delegate_project, launcher, prepare_images, trust_publisher

from domain_model_contract import activate, install
from domain_services import (
    ROOT,
    Client,
    Website,
    grants,
    rejected,
    start,
    stop,
    uid,
    wait,
    write,
)
from workbench_services import configure, wait_for


def exercise(binary, archive, domain, out, software_archive):
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="service-intake-") as tmp:
        software = domain == "software-development"
        if not software:
            # An onboarding request is accepted only where its work can run.
            binary = launcher(binary, Path(tmp))
        host, origin = start(binary, Path(tmp) / "data", None, out)
        try:
            client = Client(origin)
            if not software:
                delegate_project(client, software_archive, install, activate)
                prepare_images(client, software_archive, archive)
                trust_publisher(client, Path(tmp))
            epoch = activate(client, install(client, archive))
            pid = client.call(
                "domain.project.create",
                epoch=epoch,
                title="Site intake",
                command_id=uid(),
            )["id"]
            service = domain + ".intake"
            scope = {"service": service, "project_id": pid, "version": 1}
            noun = "feature" if software else "matter"
            configure(client, software, epoch, pid, scope, noun)
            users = grants(client, {service: scope})
            person = users["alice"][service]
            assert not person.rpc("list")["items"]
            client.call("service.publish", **scope)
            data = {"title": "工区汇总", "request": "汇总工区作业数量，保留每项来源。"}
            rejected(lambda: person.rpc("submit", input=data, request_key=uid()))
            args = {
                "resource": "draft",
                "target": uid(),
                "command_id": uid(),
                "input": data,
                "expected_revision": 0,
            }
            draft = person.rpc("command", **args)
            assert draft["value"] == data and person.rpc("command", **args) == draft
            assert (
                users["bob"][service].rpc(
                    "query", resource="draft", target=args["target"]
                )["revision"]
                == 0
            )
            rejected(lambda: person.rpc("command", **{**args, "command_id": uid()}))
            site = Website(users)
            threading.Thread(target=site.serve_forever, daemon=True).start()
            proc = subprocess.Popen(
                ["node", ROOT / "tests/entrypoints/service_browser.mjs"],
                text=True,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
            )

            def send(params):
                proc.stdin.write(json.dumps(params) + "\n")
                proc.stdin.flush()

            def drive(op, **args):
                send(dict(op=op, service=service, **args))
                result = json.loads(proc.stdout.readline())
                assert "failure" not in result, result
                return result

            try:
                send(
                    {
                        "url": site.url,
                        "logins": site.logins,
                        "out": str(out),
                        "material": False,
                    }
                )
                rid = drive("submit", mandatory=True, close=True, **data)["id"]
                wait(person, rid, ["waiting_interaction"])
                drive(
                    "respond",
                    id=rid,
                    user="editor",
                    reason="按编号去重，保留原始依据。",
                    action="确认复核",
                    close=True,
                )
                snap = wait_for(
                    lambda method, **p: person.rpc(
                        method.removeprefix("service."), **p
                    ),
                    rid,
                    lambda r: (r["progress"] or {}).get("workflow_status") is not None,
                )
                write(out, "accepted.json", snap)
                assert (
                    snap["input"] == data
                    and snap["decisions"][0]["subject"] == "editor"
                )
                drive("view", id=rid, shot="workflow")
                drive("cancel")
                stopped = wait(person, rid, ["cancelled"])
                write(out, "cancelled.json", stopped)
                print("PASS", service, "website to first workflow, cancelled", rid)
            finally:
                if proc.poll() is None:
                    send({"op": "exit"})
                    proc.wait(timeout=20)
                site.shutdown()
                site.server_close()
        finally:
            stop(host)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--software", type=Path)
    parser.add_argument("--onboarding", type=Path)
    args = parser.parse_args()
    if args.onboarding and not args.software:
        parser.error("--onboarding also needs --software: it receives the delegated work")
    for name, archive in [
        ("software-development", args.software),
        ("domain-onboarding", args.onboarding),
    ]:
        if archive:
            exercise(args.host.resolve(), archive, name, args.out.resolve() / name, args.software)
