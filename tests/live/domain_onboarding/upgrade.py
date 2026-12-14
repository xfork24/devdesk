"""J3 exercise using the extracted Host, Web and SDK, in a disposable tenant.

Only synthetic fixture workers are used. No paid Agent, existing project or
ordinary Host directory is used. The issued package is never modified.
"""

import argparse
import hashlib
import json
import os
import shutil
import sys
import tempfile
from importlib import import_module
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]


def write(path, data):
    with path.open("x", encoding="utf-8") as file:
        json.dump(data, file, ensure_ascii=False, indent=2)


def sha(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def setup(dist, out):
    (host,) = dist.glob("devdesk-core-host-*/devdesk-host")
    (source,) = dist.glob("devdesk-domain-sdk-*")
    (web,) = dist.glob("devdesk-core-web-*")
    sdk = out / "sdk"
    shutil.copytree(source, sdk)
    binary = out / "devdesk-host"
    shutil.copy2(host, binary)
    assert sha(host) == sha(binary)
    write(
        out / "inputs.json",
        {
            "host": sha(binary),
            "web": sha(web / "sandbox-assets.json"),
            "sdk": {
                str(f.relative_to(sdk)): sha(f)
                for f in sorted(sdk.rglob("*"))
                if f.is_file()
            },
            "source": str(dist),
        },
    )
    return binary, web, sdk


def load(sdk):
    # Load the released modules before importing the source-tree helpers,
    # which add the development SDK to sys.path for local tests.
    modules = sdk / "lib/materials"
    sys.path[:0] = [str(modules), str(ROOT / "tests/entrypoints")]
    run = import_module("run")
    trial = import_module("trial")
    release_smoke = import_module("release_smoke")
    upgrades = import_module("report_template_upgrade")
    release_smoke.SDK = sdk
    for module in (
        run,
        trial,
        sys.modules["verify"],
        sys.modules["report"],
        sys.modules["inputs"],
    ):
        assert Path(module.__file__).resolve().is_relative_to(modules), module.__file__
    return upgrades


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--dist", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    scenarios = parser.add_mutually_exclusive_group()
    scenarios.add_argument("--feedback", action="store_true")
    scenarios.add_argument("--in-flight", action="store_true")
    args = parser.parse_args()
    out = args.out.resolve()
    out.mkdir(mode=0o700, parents=True)
    host, web, sdk = setup(args.dist.resolve(), out)
    os.environ["DEVDESK_SDK"] = str(sdk)
    os.environ["DEVDESK_PYTHON"] = sys.executable
    with tempfile.TemporaryDirectory(dir=out) as scratch:
        os.environ["TMPDIR"] = scratch
        try:
            runner = load(sdk)
            if args.in_flight:
                probe = import_module("in_flight").pause
                runner.run(host, web, out, during_upgrade=probe)
            else:
                if args.feedback:
                    runner = import_module("history_fixture")
                runner.run(host, web, out)
        finally:
            host.unlink()
            shutil.rmtree(sdk)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions must be enabled")
    main()
