"""One order through Control, Runtime and Adapter, using released archives only.

Build them first: DEVDESK_RELEASE_OUT=DIR scripts/release/package.sh host sdk
Checkout files used here are test fixtures. The binary, SDK, SQL and tools come from DIR.
"""

import argparse
import json
import os
import re
import secrets
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

from domain_runtime import infrastructure
from runtime_pool import Pool
from runtime_saga import Order, adapter, fixture


def unpack(archives, pattern, target):
    [archive] = archives.glob(pattern)
    target.mkdir(parents=True)
    with tarfile.open(archive) as tar:
        tar.extractall(target.parent, filter="data")
        root = tar.getnames()[0].split("/")[0]
    target.rmdir()
    (target.parent / root).rename(target)
    return target


def client(root, sdk):
    """Import the published entry points the way a platform does."""
    scope = root / "consumer/node_modules/@devdesk"
    scope.mkdir(parents=True)
    (scope / "service-client").symlink_to(sdk / "service-client")
    script = """
const { createServiceClient } = await import("@devdesk/service-client");
const { createTransactionClient } = await import("@devdesk/service-client/transactions");
console.log(typeof createServiceClient, typeof createTransactionClient);
"""
    out = subprocess.check_output(
        ["node", "--input-type=module", "-e", script], cwd=scope.parent.parent, text=True
    )
    assert out.split() == ["function", "function"], out
    declared = json.loads((sdk / "service-client/package.json").read_text())
    for name in declared["files"]:
        assert (sdk / "service-client" / name).is_file(), name
    assert not declared.get("scripts"), "maintainer commands leaked into the consumer package"
    source = scope.parent.parent / "consumer.mts"
    source.write_text(
        'import {createServiceClient} from "@devdesk/service-client";\n'
        'import {createTransactionClient} from "@devdesk/service-client/transactions";\n'
        'const options = {baseUrl:"http://localhost",token:"test",scope:{project_id:"p",service:"s",version:1}};\n'
        'const feed = createServiceClient(options).feed();\n'
        'const transaction = createTransactionClient(options);\n'
    )
    tsc = Path(__file__).resolve().parents[2] / "web/node_modules/.bin/tsc"
    for mode, resolver in [("NodeNext", "NodeNext"), ("ESNext", "bundler")]:
        subprocess.run(
            [tsc, "--noEmit", "--strict", "--target", "ES2022", "--module", mode,
             "--moduleResolution", resolver, "--skipLibCheck", "false", source],
            cwd=source.parent, check=True,
        )
    for entry in declared["exports"].values():
        for path in entry.values():
            assert (sdk / "service-client" / path).is_file(), path


def units(install):
    """Every file a service template starts must exist in the installed package."""
    for unit in (install / "scripts/domain/deploy").glob("*.service"):
        for path in re.findall(r"/opt/devdesk/([^\s]+)", unit.read_text()):
            assert (install / path).exists(), (unit.name, path)


def psql(name, *options, script=""):
    return subprocess.run(
        ["docker", "exec", "-i", name, "psql", "-XAtq", "-U", "postgres", "-v", "ON_ERROR_STOP=1", *options],
        input=script, text=True, check=True, capture_output=True,
    ).stdout.strip()


def application(pool, name, install):
    """Replace the owner with an account that cannot change the ledger or its writer."""
    psql(name, script="CREATE ROLE runtime_application NOLOGIN;")
    psql(
        name, "-v", "application=runtime_application",
        script=(install / "sql/runtime/application.sql").read_text(),
    )
    password = secrets.token_hex(24)
    psql(name, script=f"CREATE ROLE service LOGIN PASSWORD '{password}' IN ROLE runtime_application;")
    url = urlsplit(pool.cfg["database"])
    pool.cfg["database"] = f"postgresql://service:{password}@127.0.0.1:{url.port}{url.path}"


def health(pool, install):
    profile = pool.root / "ops.json"
    profile.touch(mode=0o600)
    profile.write_text(json.dumps(
        {"endpoint": pool.url, "token": pool.tokens["admin"], "scope": pool.scope}
    ))
    out = subprocess.check_output(
        [sys.executable, "-B", install / "scripts/domain/ops.py", profile], text=True
    )
    report = json.loads(out)
    assert (report["live"], report["health"]) == (200, 200), report
    return report["service"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--packages", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.topology = "machines"
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        install = unpack(args.packages, "devdesk-core-host-*.tar.gz", root / "opt/host")
        sdk = unpack(args.packages, "devdesk-domain-sdk-*.tar.gz", install / "sdk/domain")
        client(root, sdk)
        units(install)
        args.host = install / "devdesk-host"
        os.environ["DEVDESK_SDK"] = str(sdk)
        with infrastructure(root) as (name, cfg), Pool(root, cfg, args) as pool:
            pool.sdk = sdk
            fixture(pool)
            system = psql(name, "-c", "select system_identifier from pg_control_system()")
            pool.cfg["arbitration"] = {
                "space": "orders", "system_id": system, "database": "postgres",
                "targets": ["bank", "stock", "sales"],
            }
            pool.start("control")
            application(pool, name, install)
            pool.start("control")
            pool.start("runtime")
            adapter(pool)
            order = Order(pool)
            for action in ("reserve", "charge", "record", "confirm"):
                order.approve(action)
            result = order.result("completed")
            result["health"] = health(pool, install)
            result["host"] = subprocess.check_output([args.host, "--version"], text=True).strip()
            (args.out / "package.json").write_text(json.dumps(result, indent=2))
    print("Released packages: ledger, application account, three roles and one settled order")


if __name__ == "__main__":
    main()
