"""Crash a disposable Host at delegation boundaries and verify exact replay."""

import argparse
import os
import tempfile
from contextlib import ExitStack
from pathlib import Path

import delegation_smoke as smoke
import release_smoke as release


def exercise(binary, sdk, nested):
    assert binary.is_file() and (sdk / "cli/devdesk-domain.mjs").is_file()
    smoke.SDK = release.SDK = sdk
    with tempfile.TemporaryDirectory(prefix="devdesk-delegation-crash-") as temp:
        folder = Path(temp)
        models = [
            (name, smoke.build(folder, name, sender, nested))
            for name, sender in [("inspect-source", True), ("inspect-target", False)]
        ]
        with ExitStack() as stack:
            children = []

            def boot():
                context = release.create_host(
                    folder, binary, None, on_spawn=children.append
                )
                return stack.enter_context(context)[0]

            def restart(phase, source, root):
                old = children[-1]
                assert old.poll() is None
                old.kill()
                old.wait(timeout=12)
                stack.close()
                new = boot()
                rows = new.call("query.workflow_delegation", **source, root=root)[
                    "items"
                ]
                assert len(rows) <= 1
                print(
                    "Restarted",
                    phase,
                    root,
                    [
                        (r["value"]["id"], r["revision"], r["value"]["status"])
                        for r in rows
                    ],
                    flush=True,
                )
                return new

            client = boot()
            smoke.check(
                client,
                *(smoke.install(client, *item) for item in models),
                nested=nested,
                restart=restart,
            )
            assert len(children) == 6


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--sdk", type=Path, default=os.environ.get("P5_SDK", smoke.SDK))
    parser.add_argument("--nested", action="store_true")
    args = parser.parse_args()
    exercise(args.host.resolve(), args.sdk.resolve(), args.nested)
