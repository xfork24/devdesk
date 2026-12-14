"""SIGKILL one disposable, credential-free report-only Host at a real render.

No source-tree Host, model, Docker, production workspace or database edits.
Uses the signed first package and manifest from history_template.py.
"""

import argparse
import base64
import os
import shutil
import signal
import subprocess
import tempfile
import time
from pathlib import Path
from uuid import uuid4

from history import read
from upgrade import load, sha, write

DOMAIN = "construction-daily"


def install(c, package):
    proof = read(package / "manifest-1.json")
    data = package / "package-1.zip"
    assert (
        proof["archive_sha256"] == sha(data)
        and proof["signed"]
        and proof["domain"]["id"] == DOMAIN
    )
    assert proof["defaults"]["orchestration"] == {"mode": "rust"}
    c.call(
        "domain.trust.add",
        publisher="Test",
        key_id="trial",
        public_key=(package / "trial.pub").read_text().strip(),
    )
    encoded = base64.b64encode(data.read_bytes()).decode()
    review = c.call("domain.review", archive=encoded)
    assert review["signature"]["status"] == "trusted"
    installed = c.call(
        "domain.install",
        archive=encoded,
        approved_review_digest=review["review_digest"],
    )
    epoch = c.call("query.domain.active")["epoch"]
    active = c.call("domain.activate", digest=installed["digest"], epoch=epoch)
    assert active["active"]["digest"] == proof["archive_sha256"]
    epoch = active["epoch"]
    project = c.call(
        "domain.project.create",
        epoch=epoch,
        title="A16 单独运行",
        command_id=uuid4().hex,
    )["id"]
    # Same operator selection as the promoted report. No interactive Agent
    # or project configuration permission is granted to the page itself.
    target = {"project_id": project, "domain_epoch": epoch}
    before = c.call("query.workspace", **target)["active_project"]
    c.call(
        "project.configuration.update",
        **target,
        command_id=uuid4().hex,
        target=project,
        expected_revision=before["revision"],
        payload={
            "role_agent_bindings": {},
            **{
                k: proof["defaults"][k]
                for k in ("standard_ref", "workflow_ref", "orchestration")
            },
        },
    )
    return {"project_id": project, "epoch": epoch}


def samples(out, mode, day):
    from report_samples import generator as gen

    group = "一" if day.endswith("16") else "二"
    quantity = 3 if group == "一" else 7
    expected = [1500, 1000, 1.50] if group == "一" else [3500, 1000, 3.50]
    gen.create_case(
        out,
        mode,
        (
            day,
            [(group, "A", quantity)] * 500,
            [(group, "A", 2)] * 500,
            [[group, "A", *expected]],
            expected[:2],
        ),
    )
    return out / mode


def driver(client, token, project, path, day):
    return subprocess.Popen(
        [
            "node",
            Path(__file__).with_suffix(".mjs"),
            client.origin,
            project,
            path,
            day,
            path.name,
        ],
        env={
            "HOME": str(Path.home()),
            "PATH": os.environ["PATH"],
            "DEVDESK_VERIFY_ACCESS_TOKEN": token,
        },
    )


def wait_for_file(browser, path, timeout=70):
    limit = time.monotonic() + timeout
    while not path.exists():
        assert time.monotonic() < limit and browser.poll() is None, path.name
        time.sleep(0.02)
    return read(path)


def freeze(host, sdk):
    limit = time.monotonic() + 35
    # pgrep only the direct children of our own Host. Never signal by name.
    while time.monotonic() < limit and host.poll() is None:
        result = subprocess.run(
            ["pgrep", "-P", str(host.pid)], capture_output=True, check=False, text=True
        )
        for identity in result.stdout.split():
            row = subprocess.run(
                ["ps", "-ww", "-o", "ppid=,command=", "-p", identity],
                capture_output=True,
                check=False,
                text=True,
            ).stdout.strip()
            if (
                row.startswith(str(host.pid) + " ")
                and row.endswith(" -E -B " + str(sdk / "lib/materials/run.py"))
                and host.poll() is None
            ):
                pid = int(identity)
                os.kill(pid, signal.SIGSTOP)
                return pid
        time.sleep(0.025)
    raise AssertionError("Did not catch the disposable Host's real material processor")


def interrupt(c, token, scope, out, host, sdk):
    day = "2026-12-16"
    path = samples(out, "interrupt", day)
    worker = None
    browser = driver(c, token, scope["project_id"], path, day)
    try:
        ready = wait_for_file(browser, path / "ready.json")
        worker = freeze(host, sdk)
        start = wait_for_file(browser, path / "started.json", 8)
        root = start["receipt"]["execution_id"]
        assert start["request"]["entity_id"] == start["receipt"]["owner_id"]
        c.timeout = 4
        before = c.call("query.domain.workflow", **scope, execution_id=root)["runtime"]
        assert before["status"] == "running" and not any(
            s["outputs"] for s in before["steps"]
        )
        assert before["inputs"]["request"]["materials"] == ready["uploads"]
        assert not c.call(
            "query.domain.entities", **scope, types=[DOMAIN + ".workbook:1"]
        )["records"]
        write(path / "before.json", before)
        host.kill()
        assert host.wait(timeout=6) == -signal.SIGKILL
        write(
            path / "interruption.json",
            {
                "host": host.pid,
                "processor": worker,
                "signal": "SIGKILL",
                "root": root,
                "published": 0,
            },
        )
        print("Interrupted before publication", root, flush=True)
    finally:
        if worker:
            os.kill(worker, signal.SIGCONT)
        if browser.wait(timeout=15):
            raise AssertionError("Browser did not submit the exact original batch")
    return start


def records(c, scope, root):
    return [
        r
        for r in c.call(
            "query.domain.entities", **scope, types=[DOMAIN + ".workbook:1"]
        )["records"]
        if r["origin"]["root_id"] == root
    ]


def observe(c, scope, start, out):
    root = start["receipt"]["execution_id"]
    events = []
    latest = None
    limit = time.monotonic() + 28
    while time.monotonic() < limit:
        view = c.call("query.domain.workflow", **scope, execution_id=root)
        run = view["runtime"]
        phases = [(s["step"], s["status"], s.get("reason")) for s in run["steps"]]
        if phases != latest:
            latest = phases
            events.append({"status": run["status"], "steps": phases})
        if run["status"] in ("completed", "failed", "cancelled", "blocked") or any(
            s["status"] == "needs_reconciliation" for s in run["steps"]
        ):
            break
        time.sleep(0.4)
    print("Restart observation", events, flush=True)
    before = read(out / "interrupt/before.json")
    for field in (
        "inputs",
        "owner_id",
        "active_plan_revision_id",
        "workflow_ref",
        "plan",
    ):
        assert run[field] == before[field], field
    products = records(c, scope, root)
    assert len(products) <= 1
    write(out / "restart.json", {"events": events, "view": view, "products": products})
    replay = c.call("domain.workflow.start", **start["request"])
    assert replay["execution_id"] == root
    write(out / "same-command.json", replay)
    return run["status"] == "completed"


def finished(c, token, scope, path, day, root):
    from history_inputs import mat
    from verify import compare_expected

    browser = driver(c, token, scope["project_id"], path, day)
    assert browser.wait(timeout=110) == 0
    receipt = read(path / "retrieved.json")
    if not root:
        root = read(path / "started.json")["receipt"]["execution_id"]
    (book,) = records(c, scope, root)
    assert receipt["ref"] == book["data"]["output"] and root in receipt["text"]
    assert compare_expected(
        mat(path / "预期日报.xlsx"), (path / "rendered.xlsx").read_bytes()
    )["verified"]
    return root, book["id"], receipt["ref"]


def main():
    parser = argparse.ArgumentParser()
    for name in ("dist", "package", "out"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--debug-host", type=Path)
    parser.add_argument(
        "--check",
        choices=("two-days", "recovery", "runtime-change"),
        default="two-days",
    )
    args = parser.parse_args()
    dist = args.dist.resolve()
    out = args.out.resolve()
    package = args.package.resolve()
    (sdk,) = dist.glob("devdesk-domain-sdk-*")
    (web,) = dist.glob("devdesk-core-web-*")
    (binary,) = dist.glob("devdesk-core-host-*/devdesk-host")
    if args.debug_host:
        binary = args.debug_host.resolve()
    load(sdk)
    from release_smoke import create_host

    out.mkdir(mode=0o700)
    write(
        out / "versions.json",
        {
            "host": sha(binary),
            "debug_host": bool(args.debug_host),
            "check": args.check,
            "web": sha(web / "sandbox-assets.json"),
            "manifest": read(package / "manifest-1.json"),
        },
    )
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        root = Path(tmp)
        processes = []
        with create_host(
            root, binary, web, docker=False, on_spawn=processes.append
        ) as (client, token):
            scope = install(client, package)
            write(out / "scope.json", scope)
            initial = interrupt(client, token, scope, out, processes[-1], sdk)
        if args.check == "runtime-change":
            # Only the second Host sees a private, API-compatible variant.
            # The original distribution, signed archive and storage are untouched.
            import release_smoke

            variant = root / "changed-sdk"
            source = sdk / "lib/materials"
            copy = variant / "lib/materials"
            shutil.copytree(source, copy)
            file = copy / "requirements.txt"
            file.chmod(0o600)
            file.write_bytes(file.read_bytes() + b"\n# altered runtime identity\n")
            assert sha(file) != sha(source / file.name)
            write(
                out / "runtime-change.json",
                {"before": sha(source / file.name), "after": sha(file)},
            )
            release_smoke.SDK = variant
        with create_host(
            root, binary, web, docker=False, on_spawn=processes.append
        ) as (client, token):
            assert len(processes) == 2 and processes[0].poll() == -signal.SIGKILL
            assert client.call("query.domain.active")["active"]["digest"] == sha(
                package / "package-1.zip"
            )
            complete = observe(client, scope, initial, out)
            if args.check == "runtime-change":
                proof = read(out / "restart.json")
                assert not complete and not proof["products"]
                (blocked,) = proof["view"]["runtime"]["steps"]
                assert blocked["status"] == "needs_reconciliation"
                assert "本地计算版本已变化" in blocked["reason"]
                return
            if args.check == "recovery":
                assert complete
                date = "2026-12-16"
                delivered = finished(
                    client,
                    token,
                    scope,
                    samples(out, "recovered", date),
                    date,
                    initial["receipt"]["execution_id"],
                )
                write(out / "summary.json", {"recovered": delivered, "scope": scope})
                return
            day = "2026-12-17"
            second = finished(
                client, token, scope, samples(out, "next", day), day, None
            )
            print("Next day delivered", second[:2], flush=True)
            repeated = finished(
                client, token, scope, samples(out, "repeat", day), day, second[0]
            )
            assert repeated == second
            print("Exact duplicate reused the original report", flush=True)
            if complete:
                date = "2026-12-16"
                finished(
                    client,
                    token,
                    scope,
                    samples(out, "recovered", date),
                    date,
                    initial["receipt"]["execution_id"],
                )
            all_books = client.call(
                "query.domain.entities", **scope, types=[DOMAIN + ".workbook:1"]
            )["records"]
            assert len(all_books) == 1 + int(complete)
            write(
                out / "summary.json",
                {
                    "completed_after_restart": complete,
                    "day2": second,
                    "repeat": repeated,
                    "published": [r["id"] for r in all_books],
                    "scope": scope,
                },
            )
            assert complete, "Interrupted render did not complete automatically"


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    os.umask(0o077)
    main()
