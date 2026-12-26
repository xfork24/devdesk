#!/usr/bin/env python3
"""Package the declarative domain-onboarding domain ZIP through the devdesk-domain CLI.

The package is declarative: domain.json, catalog/, configurations/entity-types/, ui/contributions.json,
services/<service>/ (service.json and src/, linked by the SDK into one handler module per service) and
shared/<lib>/ hold what the ZIP carries; this script stages the Web assets (injecting defaults
from catalog/defaults.json) and hands the rest to the SDK artifact's command line tool.
"""

import argparse
import json
import re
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


def check_package_contracts() -> None:
    """Fail before packaging if the Host cannot review or register a new matter."""
    catalog = ROOT / "catalog"
    manifest = json.loads((catalog / "manifest.json").read_text())
    defaults = json.loads((catalog / manifest["defaults"]).read_text())
    bindings = defaults["role_agent_bindings"]
    records = {}
    for kind in ("agent", "capability", "workflow"):
        for relative in manifest["types"][kind]:
            record = json.loads((catalog / relative).read_text())
            records[f"{record['identity']}:{record['revision']}"] = record
    # New work starts only these. Work on an older workflow keeps the agents it froze, and
    # an agent carries one revision of each skill, so the defaults do not serve old revisions.
    started = {defaults["workflow_ref"]}
    for path in ROOT.glob("services/*/service.json"):
        operations = json.loads(path.read_text()).get("operations", {}).values()
        started |= {o["fixed"]["workflow_ref"] for o in operations if "workflow_ref" in o.get("fixed", {})}
    for ref in sorted(started):
        workflow = records[ref]
        for step in workflow["data"]["steps"]:
            if step["executor"]["type"] != "agent":
                continue
            agent_ref = bindings[step["executor"]["role_ref"]]
            capability = records[records[agent_ref]["capability_ref"]]
            missing = set(step.get("required_skill_refs", [])) - set(capability.get("skills", []))
            if missing:
                raise SystemExit(f"{ref}/{step['key']}: {agent_ref} missing skills {sorted(missing)}")

    lifecycle = json.loads((ROOT / "services/lifecycle/service.json").read_text())
    target = lifecycle["operations"]["receive"]["fixed"]["type_ref"]
    entity = json.loads((ROOT / "configurations/entity-types/model.json").read_text())[target]
    properties = entity["schema"]["properties"]
    for key in ("naming", "repository_request"):
        if properties.get(key) != lifecycle["input_schema"]["properties"][key]:
            raise SystemExit(f"{target}: {key} must match the lifecycle intake schema")

    # The page addresses each intake service at the exact (service, version) pair
    # the installed package declares; a version bump must update web.mjs too.
    web = (ROOT / "web.mjs").read_text()
    for constant, path in (
        ("lifecycleVersion", "services/lifecycle/service.json"),
        ("legacyIntakeVersion", "services/intake/service.json"),
    ):
        declared = json.loads((ROOT / path).read_text())["version"]
        match = re.search(rf"^const {constant} = (\d+);", web, re.M)
        if not match or int(match.group(1)) != declared:
            raise SystemExit(
                f"web.mjs: {constant} does not match the declared {path} version {declared}"
            )


def check_page_entry(web_source: str, defaults: dict) -> None:
    """The page lists and creates matters by entity type and starts them by workflow.

    The two are versioned apart (a workflow bump keeps the type), so the page's
    unifiedType must be a declared type bound to unifiedFlow, the default workflow.
    """
    def constant(name: str) -> str:
        match = re.search(rf'^const {name} = "([^"]+)";', web_source, re.M)
        if not match:
            raise SystemExit(f"web.mjs: missing const {name}")
        return match.group(1)

    kind, flow = constant("unifiedType"), constant("unifiedFlow")
    declared = json.loads((ROOT / "configurations/entity-types/model.json").read_text())
    if kind not in declared:
        raise SystemExit(f"web.mjs: unifiedType {kind} is not a declared entity type")
    if flow not in declared[kind].get("workflows", {}):
        raise SystemExit(f"web.mjs: entity type {kind} does not start {flow}")
    if defaults.get("workflow_ref") != flow:
        raise SystemExit(f"web.mjs: unifiedFlow {flow} is not the default workflow {defaults.get('workflow_ref')}")


def stage_ui(web_dir: Path, sdk_root: Path = SDK) -> None:
    """Stage ui/web assets into web_dir with defaults from catalog/defaults.json."""
    web_dir.mkdir(parents=True, exist_ok=True)
    shutil.copy2(sdk_root / "lib/team-definition.mjs", web_dir / "team-definition.mjs")
    for name in ("onboarding.css", "attachments.mjs", "target.mjs", "holdout.mjs"):
        shutil.copy2(ROOT / name, web_dir / name)
    defaults = json.loads((ROOT / "catalog/defaults.json").read_text())
    embedded = json.dumps({k: defaults[k] for k in DEFAULT_KEYS if k in defaults})
    web_source = (ROOT / "web.mjs").read_text()
    check_page_entry(web_source, defaults)
    (web_dir / "workbench.mjs").write_text(
        web_source.replace("/*DEFAULTS*/null", embedded, 1)
    )


def build(output: Path, *, runtime_only: bool = False) -> None:
    check_package_contracts()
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
