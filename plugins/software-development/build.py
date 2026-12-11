#!/usr/bin/env python3
"""Package the software-development domain ZIP through the devdesk-domain CLI.

The package is declarative: domain.json and catalog/ hold what the ZIP carries; this script
only brings in the Web bundle and hands the rest to the SDK artifact's command line tool.
Build independence: the CLI needs the SDK directory, this package directory, Node and Python
(with jsonschema). Set DEVDESK_SDK to an SDK artifact to build without kernel sources.
"""
import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
PACKAGE = Path(__file__).resolve().parent
DOMAIN = "software-development"
VERSION = json.loads((PACKAGE / "domain.json").read_text())["version"]


def source(kind, name, data, **refs):
    """Construct a declarative catalog source record in the software-development namespace."""
    return {
        "type": kind,
        "identity": f"{DOMAIN}.{name}",
        "revision": 1,
        "name": name,
        "scope": "global",
        "data": data,
        **refs,
    }


def sdk():
    found = os.environ.get("DEVDESK_SDK") or (REPO / "sdk/domain")
    if not (Path(found) / "cli/devdesk-domain.mjs").exists():
        raise SystemExit(f"找不到 SDK：{found} 里没有 cli/devdesk-domain.mjs")
    return Path(found).resolve()


def build_web(web_dir: Path) -> None:
    """Bundle the package's UI with its own Vite config; tooling comes from node_modules."""
    modules = PACKAGE / "web/node_modules"
    shared = REPO / "web/node_modules"
    if not modules.exists() and (shared / ".bin/vite").is_file():
        try:
            modules.symlink_to(os.path.relpath(shared, modules.parent), target_is_directory=True)
        except FileExistsError:
            pass
    vite = modules / ".bin/vite"
    if not vite.is_file():
        raise SystemExit("找不到 vite；先在包或 web 目录安装依赖")
    subprocess.run([str(vite), "build", "--outDir", str(web_dir.resolve())], cwd=PACKAGE / "web",
                   env={**os.environ, "DEVDESK_SDK": str(sdk())}, check=True)


def build(target: Path, web: Path | None = None, *, extra_sources=(), version: str = VERSION,
          runtime_only: bool = False) -> None:
    """Build the software-development ZIP via devdesk-domain, optionally with extra probe sources."""
    env = {**os.environ, "DEVDESK_PYTHON": sys.executable}
    cli = str(sdk() / "cli/devdesk-domain.mjs")
    if not extra_sources and version == VERSION:
        command = ["node", cli, "build", str(PACKAGE), "--sdk", str(sdk()), "--out", str(target)]
        if runtime_only:
            command += ["--no-ui"]
        else:
            assert web is not None, "web directory is required unless runtime_only=True"
            command += ["--asset", f"{web}:ui/web"]
        subprocess.run(command, env=env, check=True)
        return

    with tempfile.TemporaryDirectory(prefix="devdesk-sd-build-") as stage_root:
        staged = Path(stage_root) / "package"
        shutil.copytree(PACKAGE, staged, ignore=shutil.ignore_patterns("node_modules", "dist"))
        if version != VERSION:
            domain_path = staged / "domain.json"
            domain = json.loads(domain_path.read_text())
            domain["version"] = version
            domain_path.write_text(json.dumps(domain, ensure_ascii=False, indent=2) + "\n")
        if extra_sources:
            manifest_path = staged / "catalog/manifest.json"
            manifest = json.loads(manifest_path.read_text())
            for record in extra_sources:
                rel = f"extra/{record['identity']}-v{record['revision']}.json"
                dest = staged / "catalog" / rel
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_text(json.dumps(record, ensure_ascii=False, indent=2) + "\n")
                manifest["types"].setdefault(record["type"], []).append(rel)
            manifest_path.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n")
            subprocess.run(["node", cli, "check", str(staged), "--sdk", str(sdk()), "--write"],
                           env=env, check=True)
        command = ["node", cli, "build", str(staged), "--sdk", str(sdk()), "--out", str(target)]
        if runtime_only:
            command += ["--no-ui"]
        else:
            assert web is not None, "web directory is required unless runtime_only=True"
            command += ["--asset", f"{web}:ui/web"]
        subprocess.run(command, env=env, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", action="version", version=VERSION)
    parser.add_argument("target", type=Path)
    parser.add_argument("--web-dir", type=Path,
                        help="use an already-built Web bundle instead of building one")
    parser.add_argument("--runtime-only", action="store_true",
                        help="omit the Web target; used to build test fixtures")
    parser.add_argument("--rebuild-web", action="store_true",
                        help="build the Web bundle even if an old one exists")
    args = parser.parse_args()

    web_dir = None
    if not args.runtime_only:
        web_dir = args.web_dir or (REPO / "target/web/software")
        if args.web_dir is None or args.rebuild_web:
            build_web(web_dir)
        if not web_dir.exists():
            raise SystemExit(f"Web 构建产物缺失：{web_dir}")
    try:
        build(args.target, web_dir, runtime_only=args.runtime_only)
    except subprocess.CalledProcessError as error:
        raise SystemExit(error.returncode)


if __name__ == "__main__":
    main()
