#!/usr/bin/env python3
"""Package the ecommerce-outbound domain ZIP through the devdesk-domain CLI.

Build independence: only needs the SDK artifact, this package directory, Node, and Python
(with jsonschema). Set DEVDESK_SDK to an SDK artifact to build without kernel sources.
"""
import argparse
import os
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
PACKAGE = Path(__file__).resolve().parent
VERSION = "0.1.16"


def sdk():
    found = os.environ.get("DEVDESK_SDK") or (REPO / "sdk/domain")
    if not (Path(found) / "cli/devdesk-domain.mjs").exists():
        raise SystemExit(f"找不到 SDK：{found} 里没有 cli/devdesk-domain.mjs")
    return Path(found).resolve()


def build_web(web_dir: Path) -> None:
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

    command = [
        "node", str(sdk() / "cli/devdesk-domain.mjs"), "build", str(PACKAGE),
        "--sdk", str(sdk()), "--out", str(args.target),
    ]
    if not args.runtime_only:
        web_dir = args.web_dir or (REPO / "target/web/ecommerce-outbound")
        if args.web_dir is None or args.rebuild_web:
            build_web(web_dir)
        if not web_dir.exists():
            raise SystemExit(f"Web 构建产物缺失：{web_dir}")
        command += ["--asset", f"{web_dir}:ui/web"]
    else:
        command += ["--no-ui"]
    run = subprocess.run(command, env={**os.environ, "DEVDESK_PYTHON": sys.executable})
    raise SystemExit(run.returncode)


if __name__ == "__main__":
    main()
