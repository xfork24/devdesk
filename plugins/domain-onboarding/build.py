"""Build the onboarding package without requiring a separate UI dependency tree."""

import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
SDK = Path(os.environ.get("DEVDESK_SDK", ROOT.parents[1] / "sdk/domain")).resolve()
VERSION = "0.2.2"


def build(output):
    env = {
        **os.environ,
        "DEVDESK_SDK": str(SDK),
        "DEVDESK_PYTHON": os.environ.get("DEVDESK_PYTHON", sys.executable),
    }
    with tempfile.TemporaryDirectory(prefix="devdesk-intake-") as directory:
        target = Path(directory) / "source"
        subprocess.run(["node", ROOT / "model.mjs", target], env=env, check=True)
        for args in (["check", target], ["build", target, "--out", output.resolve()]):
            subprocess.run(
                ["node", SDK / "cli/devdesk-domain.mjs", *args], env=env, check=True
            )


if __name__ == "__main__":
    if sys.argv[1:] == ["--version"]:
        print(VERSION)
    elif len(sys.argv) == 2:
        build(Path(sys.argv[1]))
    else:
        sys.exit("Usage: build.py --version | OUTPUT.zip")
