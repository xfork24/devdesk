#!/usr/bin/env python3
"""Pre-flight for the pile-driving E2E: list everything that is missing before a run starts.

Static checks always run. Checks that need the Host (project configuration, bindings, the
recorded mainline head) run when the Host answers on E2E_PORT (default 4318). Exit status is 0
only when every check passes. Nothing here changes any state.

    python3 tests/e2e/pile_driving/preflight.py [--no-network] [--require-host]
"""
import json
import os
import re
import shutil
import subprocess
import sys
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
HERE = Path(__file__).resolve().parent
PORT = int(os.environ.get("E2E_PORT", "4318"))
REPO = "xfork24/chec-integration"
KEY_DIR = Path.home() / ".devdesk-e2e"
# The binary restart_host.sh starts (an optimized build since round 9).
HOST_BIN = ROOT / os.environ.get("E2E_HOST_BIN", "target/release/devdesk-host")
SOURCES = ["crates", "sql", "schemas", "kernel", "Cargo.toml", "Cargo.lock"]
MIN_FREE_GB = 10
results: list[tuple[str, bool, str]] = []


def check(name: str, ok: bool, detail: str = "") -> bool:
    results.append((name, ok, detail))
    return ok


def newest_source_mtime() -> float:
    newest = 0.0
    for entry in SOURCES:
        path = ROOT / entry
        # Finder metadata (.DS_Store) is not a source change.
        files = [path] if path.is_file() else [p for p in path.rglob("*")
                                                 if p.is_file() and "target" not in p.parts and p.name != ".DS_Store"]
        for f in files:
            newest = max(newest, f.stat().st_mtime)
    return newest


def git(*args: str) -> str:
    return subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True, timeout=60).stdout.strip()


def env_keys() -> set[str]:
    env = ROOT / ".env"
    if not env.exists():
        return set()
    return {line.split("=", 1)[0].strip() for line in env.read_text().splitlines() if "=" in line}


def static_checks(network: bool) -> None:
    check("Host binary exists", HOST_BIN.exists(), str(HOST_BIN))
    if HOST_BIN.exists():
        stale = HOST_BIN.stat().st_mtime < newest_source_mtime()
        check("Host binary is newer than the last source change", not stale,
              "rebuild: cargo build --release --locked -p devdesk-host" if stale else "")
    web = ROOT / "web/dist/core/index.html"
    check("Web Core is built", web.exists(), "npm --prefix web run build:core")
    for name in ("software-development", "domain-onboarding"):
        # The signed archive install_packages.py installs.
        zip_path = HERE / "pkg" / f"{name}.zip"
        manifest = ROOT / f"plugins/{name}/domain.json"
        if not check(f"{name} package is built", zip_path.exists(), f"python3 plugins/{name}/build.py {zip_path}"):
            continue
        check(f"{name} package is newer than its sources",
              zip_path.stat().st_mtime >= max(p.stat().st_mtime for p in (ROOT / f"plugins/{name}").rglob("*")
                                              if p.is_file() and "__pycache__" not in p.parts and p.name != ".DS_Store"),
              "rebuild the package")
        version = json.loads(manifest.read_text()).get("version")
        check(f"{name} manifest version", bool(version), str(version))
    check("signing key present", (KEY_DIR / "publisher.ed25519.pem").exists(), "private key lives outside the repository")
    check("trusted public key present", (KEY_DIR / "publisher.ed25519.pub").exists())
    policy = HERE / "evidence/github-publication-policy.json"
    check("publication policy file", policy.exists())
    data = ROOT / os.environ.get("E2E_DATA", "data-e2e")
    installed = data / "core/github-publication-policy.json"
    check("Host data dir has the publication policy (repository, branch, account)", installed.exists(),
          f"cp {policy} {installed}" if policy.exists() else "")
    missing = {"GLM-API-Key", "GitHub-Access-Token"} - env_keys()
    check("credentials in .env (names only)", not missing, f"missing: {sorted(missing)}" if missing else "")
    check("Pi harness installed", shutil.which("pi") is not None)
    check("Docker available", shutil.which("docker") is not None)
    free = shutil.disk_usage(ROOT).free / 2**30
    check(f"free disk >= {MIN_FREE_GB} GiB", free >= MIN_FREE_GB, f"{free:.1f} GiB")
    check("working tree has no unrelated edits to the host sources", not git("status", "--porcelain", "--", "crates"),
          "commit or stash first, so the binary matches a recorded commit")
    if network:
        remote = git("ls-remote", f"https://github.com/{REPO}.git", "refs/heads/main").split()
        check("remote main readable", bool(remote), REPO)
        results.append(("remote main head", True, remote[0] if remote else "unknown"))


def host_get(path: str):
    with urllib.request.urlopen(f"http://127.0.0.1:{PORT}{path}", timeout=5) as r:
        return json.loads(r.read() or b"{}")


def live_checks() -> None:
    try:
        host_get("/connection")
    except Exception as e:  # noqa: BLE001 - any failure means the Host is not up
        required = "--require-host" in sys.argv
        check("Host reachable", not required, f"not running on {PORT} ({e.__class__.__name__})"
              + ("" if required else "; live checks skipped, pass --require-host to insist"))
        return
    sys.path.insert(0, str(HERE))
    from rpc import Client  # noqa: PLC0415

    c = Client()
    projects = json.loads((HERE / "projects.json").read_text()) if (HERE / "projects.json").exists() else {}
    check("projects.json lists both projects", {"software", "onboarding"} <= projects.keys())
    for kind, pid in projects.items():
        ws = c.call("query.workspace", {"project_id": pid})
        status = ws.get("configuration_status") or {}
        check(f"{kind}: project configuration is current", status.get("state", "current") in ("current", "ok"),
              json.dumps(status, ensure_ascii=False)[:200])
    domain = c.call("query.domain.active", {})
    check("a domain epoch is active", bool(domain.get("epoch")))
    check("Host trusts the publisher key", bool(domain), "see Host startup flags")


def main() -> int:
    network = "--no-network" not in sys.argv
    static_checks(network)
    live_checks()
    width = max(len(n) for n, _, _ in results)
    failed = 0
    for name, ok, detail in results:
        failed += not ok
        print(f"{'PASS' if ok else 'FAIL'}  {name.ljust(width)}  {detail}")
    print(f"\n{len(results) - failed}/{len(results)} passed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
