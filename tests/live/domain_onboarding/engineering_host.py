"""Start a private software Host and a synthetic, loopback-only pull request target."""

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from local_engineering_git import REPO, URL, _test_environment, install
from rsi_host import ROOT, start, write

__all__ = ["OUTPUT", "REPO", "ROOT", "run", "seed", "write"]

OUTPUT = ROOT / "target/domain-onboarding/engineering-live"
VERSION = json.loads((ROOT / "plugins/software-development/domain.json").read_bytes())[
    "version"
]
ARCHIVE = ROOT / f"target/domain-onboarding/packages/software-development-{VERSION}.zip"
HARNESSES = {
    "builtin-harness-" + key
    for key in [
        "codex-managed:2",
        "dsh-multi-provider:3",
        "pi-managed:2",
        "opencode-managed:2",
        "zcode-managed:3",
    ]
}


def is_isolated_trial(root):
    return root.parent == OUTPUT.parent and (
        root.name in ("engineering-live", "joint-live", "change-live")
        or bool(re.fullmatch(r"service-live-[0-9]{8,12}", root.name))
        or bool(re.fullmatch(r"p5-j2-(?:fixed-)?[0-9]{8,12}", root.name))
    )


def seed(root, *, sdk=None, plan=None):
    directory = root / "seed"
    if root.name.startswith("p5-j2-") and not (sdk and plan):
        raise ValueError("Use the released SDK and the frozen settlement model")
    if not directory.exists():
        subprocess.run(
            [
                "node",
                (sdk or ROOT / "sdk/domain").resolve() / "cli/devdesk-domain.mjs",
                "build-report",
                plan or ROOT / "tests/fixtures/domain-models/report-plan.json",
                "--out",
                root / "seed.zip",
                "--source-dir",
                directory,
            ],
            check=True,
            env={**os.environ, "DEVDESK_PYTHON": sys.executable},
        )
    if (directory / ".git").exists():
        return directory
    if plan:
        from settlement_trial import instrument

        instrument(root, directory, plan)
    else:
        web = directory / "ui/web"
        entry = web / "reports.mjs"
        entry.write_text(
            'import { quantityHint } from "./quantity.mjs";\nimport { labourHint } from "./labour.mjs";\n'
            + entry.read_text().replace(
                "h(MaterialPicker, {",
                """i < 2 && h("p", null, [quantityHint, labourHint][i](files[i]?.[0]?.name)),
                h(MaterialPicker, {""",
            )
        )
        for label, key in [("工程量", "quantity"), ("人工", "labour")]:
            (web / (key + ".mjs")).write_text(
                f'export function {key}Hint(filename) {{ return "{label}"; }}\n'
            )
    config = directory / ".devdesk/tests.json"
    config.parent.mkdir(exist_ok=True)
    write(
        config,
        {
            "language": "JavaScript",
            "independent_runner": "node_test",
            "regression": {
                "runner": "node_test",
                "files": ["tests/contract.test.mjs", "tests/report.test.mjs"],
                "timeout_seconds": 60,
            },
        },
    )
    return directory


def glm_only(path, destination):
    prefixes = {"GLM_API_KEY", "ZAI_CODING_CN_API_KEY", "ZHIPU_API_KEY"}
    filtered = [
        row.removeprefix("export ")
        for row in path.read_text().splitlines()
        if row.strip()
        .removeprefix("export ")
        .partition("=")[0]
        .strip()
        .replace("-", "_")
        .upper()
        in prefixes
    ]
    if not filtered:
        raise ValueError("Missing model credential")
    destination.write_text("\n".join(filtered) + "\n")
    destination.chmod(0o600)


def run(args):
    root = args.output.resolve()
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    if root.stat().st_mode & 0o077 or not is_isolated_trial(root):
        raise ValueError("Use a private, dedicated trial directory")
    if args.resume != (root / "loopback/trial.git").is_dir():
        raise ValueError("Explicit resume required for an existing trial repository")
    harnesses = HARNESSES
    if root.name.startswith("service-live-"):
        from joint_service import DSH, PI, service_seed

        directory = service_seed(root, args)
        if not args.mixed:
            harnesses = {DSH, PI}
    else:
        directory = seed(
            root, sdk=getattr(args, "sdk", None), plan=getattr(args, "plan", None)
        )
    daemon = install(root, directory)
    try:
        env = {
            "PATH": str(root / "bin") + os.pathsep + os.environ["PATH"],
            "DEVDESK_GITHUB_LOCAL_AUTH": "cli",
        }
        query = subprocess.check_output(
            ["git", "ls-remote", "--heads", URL, "main"],
            text=True,
            env={**_test_environment(), **env},
        )
        if not query.endswith("refs/heads/main\n"):
            raise RuntimeError("Isolated git endpoint did not answer")
        with tempfile.TemporaryDirectory(dir=root) as temp:
            path = Path(temp) / "model.env"
            glm_only(args.credentials, path)
            args.credentials = path
            args.publish_sample = True
            start(root / "host", args, extra_env=env, harness_ids=harnesses)
    finally:
        daemon.terminate()
        daemon.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", type=Path, default=ROOT / "target/debug/devdesk-host")
    parser.add_argument("--output", type=Path, default=OUTPUT)
    parser.add_argument("--archive", type=Path, default=ARCHIVE)
    parser.add_argument("--sdk", type=Path)
    parser.add_argument("--web", type=Path)
    parser.add_argument("--plan", type=Path)
    parser.add_argument("--release-credentials", action="store_true")
    parser.add_argument("--credentials", type=Path, default=ROOT / ".env")
    parser.add_argument("--auth", type=Path, default=Path.home() / ".codex/auth.json")
    parser.add_argument("--seconds", type=int, default=5400)
    parser.add_argument("--resume", action="store_true")
    os.umask(0o077)
    run(parser.parse_args())
