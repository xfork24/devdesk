#!/usr/bin/env python3
"""Package the declarative domain-onboarding domain ZIP through the devdesk-domain CLI.

The package is declarative: domain.json, catalog/, configurations/entity-types/, ui/contributions.json,
services/<service>/ (service.json and src/, linked by the SDK into one handler module per service) and
shared/<lib>/ hold what the ZIP carries; this script stages the Web assets (injecting defaults
from catalog/defaults.json) and hands the rest to the SDK artifact's command line tool.
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
SDK = Path(os.environ.get("DEVDESK_SDK", ROOT.parents[1] / "sdk/domain")).resolve()
VERSION = json.loads((ROOT / "domain.json").read_text())["version"]
DEFAULT_KEYS = (
    "standard_ref",
    "workflow_ref",
    "orchestration",
    "role_agent_bindings",
    "orchestrator_role_ref",
)


def stage_ui(web_dir: Path, sdk_root: Path = SDK) -> None:
    """Stage ui/web assets into web_dir with defaults from catalog/defaults.json."""
    web_dir.mkdir(parents=True, exist_ok=True)
    shutil.copy2(sdk_root / "lib/team-definition.mjs", web_dir / "team-definition.mjs")
    for name in ("onboarding.css", "attachments.mjs", "target.mjs", "holdout.mjs"):
        shutil.copy2(ROOT / name, web_dir / name)
    defaults = json.loads((ROOT / "catalog/defaults.json").read_text())
    embedded = json.dumps({k: defaults[k] for k in DEFAULT_KEYS if k in defaults})
    web_source = (ROOT / "web.mjs").read_text()
    (web_dir / "workbench.mjs").write_text(
        web_source.replace("/*DEFAULTS*/null", embedded, 1)
    )


def build(output: Path, *, runtime_only: bool = False) -> None:
    env = {
        **os.environ,
        "DEVDESK_SDK": str(SDK),
        "DEVDESK_PYTHON": os.environ.get("DEVDESK_PYTHON", sys.executable),
    }
    cli = str(SDK / "cli/devdesk-domain.mjs")
    if runtime_only:
        subprocess.run(
            ["node", cli, "build", str(ROOT), "--sdk", str(SDK), "--no-ui", "--out", str(output.resolve())],
            env=env,
            check=True,
        )
        return
    with tempfile.TemporaryDirectory(prefix="devdesk-onboarding-ui-") as directory:
        web_dir = Path(directory) / "web"
        stage_ui(web_dir, SDK)
        subprocess.run(
            [
                "node",
                cli,
                "build",
                str(ROOT),
                "--sdk",
                str(SDK),
                "--asset",
                f"{web_dir}:ui/web",
                "--out",
                str(output.resolve()),
            ],
            env=env,
            check=True,
        )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", action="store_true", help="Print domain package version")
    parser.add_argument("--runtime-only", action="store_true", help="Build without UI assets")
    parser.add_argument("output", nargs="?", type=Path, help="Output ZIP path")
    args = parser.parse_args()
    if args.version:
        print(VERSION)
        return
    if not args.output:
        parser.error("OUTPUT.zip is required")
    build(args.output, runtime_only=args.runtime_only)


if __name__ == "__main__":
    main()
