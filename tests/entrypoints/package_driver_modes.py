"""Driver-mode matrix for the built-in domain packages. Never contacts a real model.

Builds the software-development and domain-onboarding ZIPs from a source tree, then runs
`builtin_packages_run_in_every_driver_mode` (crates/host/src/domains/package_modes_tests.rs),
which installs both packages and starts every standalone entry workflow once per mode
(manual, rust, agent, agent_auto). The per-cell evidence lands in <out>/driver-modes.json.

    python3 tests/entrypoints/package_driver_modes.py [--source <checkout>] [--case <workflow>]
        [--packages <directory with the two built ZIPs>]

`--packages` tests archives that are already built, which is what a release does; they must
come from the same commit as `--source`. `--source` defaults to this checkout. Point it at a clean `git worktree` to check a commit
without the working tree's uncommitted changes. The packages need `jsonschema`
(scripts/check/requirements.txt) in the interpreter that runs this script.
"""

import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PACKAGES = ("software-development", "domain-onboarding")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--source", type=Path, default=ROOT, help="tree the ZIPs are built from")
    parser.add_argument("--case", help="only workflows whose ref contains this text")
    parser.add_argument("--packages", type=Path, help="use <package>.zip from here instead of building")
    parser.add_argument("--out", type=Path, help="directory for the ZIPs and driver-modes.json")
    args = parser.parse_args()
    out = (args.out or Path(tempfile.mkdtemp(prefix="devdesk-driver-modes-"))).resolve()
    out.mkdir(parents=True, exist_ok=True)
    # The test reads workflow and skill definitions from <out>/src/plugins.
    link = out / "src"
    if not link.exists():
        link.symlink_to(args.source.resolve(), target_is_directory=True)
    env = {**os.environ, "DEVDESK_PYTHON": os.environ.get("DEVDESK_PYTHON", sys.executable)}
    for package in PACKAGES:
        if args.packages:
            shutil.copyfile(args.packages / f"{package}.zip", out / f"{package}.zip")
            continue
        build = args.source / "plugins" / package / "build.py"
        subprocess.run([sys.executable, str(build), str(out / f"{package}.zip")], env=env, check=True)
    env["DEVDESK_TEST_PACKAGES"] = str(out)
    if args.case:
        env["DEVDESK_TEST_MODE_CASE"] = args.case
    result = subprocess.run(
        ["cargo", "test", "-p", "devdesk-host", "--locked", "builtin_packages_run_in_every_driver_mode",
         "--", "--ignored", "--nocapture"],
        cwd=ROOT,
        env=env,
    )
    print(f"evidence: {out / 'driver-modes.json'}")
    return result.returncode


if __name__ == "__main__":
    sys.exit(main())
