"""Kill only our disposable child Host after each observable release boundary."""

import argparse
import os
import tempfile
from contextlib import contextmanager
from pathlib import Path
from uuid import uuid4

import release_smoke as smoke


@contextmanager
def boot(folder, binary):
    children = []
    with smoke.create_host(folder, binary, None, on_spawn=children.append) as (
        client,
        _,
    ):
        (child,) = children

        def interrupt(stage):
            assert child.poll() is None
            child.kill()
            assert child.wait(timeout=15) == -9
            print("Stopped isolated Host at", stage, flush=True)

        yield client, interrupt


def exercise(binary, sdk):
    assert binary.is_file() and (sdk / "cli/devdesk-domain.mjs").is_file()
    smoke.SDK = sdk
    with tempfile.TemporaryDirectory(prefix="devdesk-release-restart-") as temp:
        folder = Path(temp)
        archive = smoke.compile_fixture(folder)
        with boot(folder, binary) as (client, interrupt):
            scope = smoke.exercise(client, folder, archive, configure_only=True)
            batch = smoke.Reports()
            batch.setUp()
            root, digest = smoke.publish(client, scope, batch, stop_after_approval=True)
            job = smoke.wait_job(client, scope, root, "installed")
            assert job["installed_digest"] == digest
            assert len(set(job["approvals"])) == 3
            interrupt("installed")

        stages = ["installed", "activating", "activated", "created", "awaiting_first"]
        identity = (
            "release_id",
            "approvals",
            "installed_digest",
            "epoch",
            "project",
            "adopted",
            "configured_revision",
        )

        def same_job(prior, current):
            for key in identity:
                if key in prior:
                    assert current[key] == prior[key], key

        for stage in stages[1:]:
            with boot(folder, binary) as (client, interrupt):
                current = smoke.wait_job(client, scope, root, stage)
                same_job(job, current)
                job = current
                interrupt(stage)

        with boot(folder, binary) as (client, interrupt):
            current = smoke.wait_job(client, scope, root, "awaiting_first")
            same_job(job, current)
            assert current["project"] and current["adopted"]["digest"]
            (row,) = client.call("query.workflow_release", **scope, root=root)["items"]
            command = dict(
                **scope,
                command_id=uuid4().hex,
                expected_revision=row["revision"],
                release_id=job["release_id"],
                archive_sha256=digest,
                reason="Stop isolated pilot before first use",
                action="rollback",
                previous_digest=None,
            )
            pending = client.call("workflow.release.reconcile", **command)["value"]
            assert pending["state"] == "rolling_back"
            interrupt("rolling_back")

        with boot(folder, binary) as (client, _):
            final = smoke.wait_job(client, scope, root, "rolled_back")
            same_job(job, final)
            assert final["restored"]["active"] is None
            assert final["restored"]["projects"] == [job["project"]]
            assert (
                client.call("workflow.release.reconcile", **command)["value"] == final
            )
            transitions = [item["to"] for item in final["history"]]
            assert transitions == stages + ["rolling_back", "rolled_back"], transitions
            print("PASS", root, job["release_id"], digest, job["project"], transitions)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--sdk", type=Path, default=os.environ.get("P5_SDK", smoke.SDK))
    args = parser.parse_args()
    exercise(args.host.resolve(), args.sdk.resolve())
