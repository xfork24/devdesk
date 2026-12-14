"""Private loopback Host for the onboarding team RSI exercise. No repository or Git credentials."""

import argparse
import base64
import json
import os
import re
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tests/live"))
from client import Client
from delivery_target import install_probe_auth, stop_probe_host
from probe_credentials import TRIALS, clean_session_credentials


def write(path, value):
    path.with_suffix(".tmp").write_text(json.dumps(value, ensure_ascii=False, indent=2))
    path.with_suffix(".tmp").replace(path)


def installed_harnesses(client, refs):
    """Match this Host's Linux image receipts to the requested Harness revisions."""
    if not refs:
        return set()
    rows = client.rpc("query.runtime_installations")["installations"]
    keys = {
        (r["key"]["provider"], r["key"]["version"])
        for r in rows
        if r["key"]["os"] == "linux"
        and r["artifact"]["kind"] == "docker_image"
        and re.fullmatch(r"sha256:[0-9a-f]{64}", r["artifact"]["image_id"])
    }
    records = client.rpc("query.configuration_records", {"refs": sorted(refs)})[
        "records"
    ]
    return {
        record["id"]
        for record in records
        if record["id"] in refs
        and (record["data"]["provider"], record["data"]["runtime_version"]) in keys
    }


def start(out, args, *, extra_env=None, harness_ids=None):
    out.mkdir(parents=True, mode=0o700, exist_ok=args.resume)
    if not out.is_dir() or out.stat().st_mode & 0o077:
        raise ValueError("Private directory required")
    env = {
        k: v
        for k, v in os.environ.items()
        if k
        in (
            "PATH",
            "HOME",
            "USER",
            "TMPDIR",
            "LANG",
            "DOCKER_HOST",
            "DOCKER_CONTEXT",
            "DOCKER_CONFIG",
        )
    }
    env["DEVDESK_ENV_FILE"] = str(args.credentials.resolve())
    env.update(extra_env or {})
    extra = []
    if getattr(args, "publish_sample", False):
        sdk = ROOT / "sdk/domain"
        if not args.resume:
            subprocess.run(
                ["node", sdk / "cli/devdesk-domain.mjs", "keygen"],
                cwd=out,
                check=True,
                stdout=subprocess.DEVNULL,
            )
        env.update(
            DEVDESK_DOMAIN_SIGN_KEY=str(out / "publisher.ed25519.pem"),
            DEVDESK_SDK=str(sdk),
            DEVDESK_PYTHON=sys.executable,
            LANG="en_US.UTF-8",
        )
        if os.getenv("TESSDATA_PREFIX"):
            env["TESSDATA_PREFIX"] = os.environ["TESSDATA_PREFIX"]
        extra = ["--web-dir", str(ROOT / "web/dist/core")]
    log = out / "host.log"
    started_ns = time.time_ns()
    with log.open("w") as stream:
        child = subprocess.Popen(
            [
                args.host.resolve(),
                *extra,
                "--host",
                "127.0.0.1",
                "--port",
                "0",
                "--data",
                str(out / "data"),
            ],
            cwd=out,
            env=env,
            stdout=stream,
            stderr=stream,
        )
    cleanup = None
    try:
        for _ in range(300):
            match = re.search(r"http://127\.0\.0\.1:[1-9]\d*", log.read_text())
            if match:
                break
            if child.poll() is not None:
                raise RuntimeError(f"Host launch failed, see {log}")
            time.sleep(0.1)
        if not match:
            raise RuntimeError("Host failed to start")
        url = match.group()
        cleanup = install_probe_auth(
            out / "data", args.auth.resolve(), resume=args.resume
        )
        client = Client(url)
        if not args.resume:
            if extra:
                client.rpc(
                    "domain.trust.add",
                    {
                        "key_id": "construction-daily-key",
                        "publisher": "construction-daily",
                        "public_key": (out / "publisher.ed25519.pub")
                        .read_text()
                        .strip(),
                    },
                )
            raw = base64.b64encode(args.archive.read_bytes()).decode()
            reviewed = client.rpc("domain.review", {"archive": raw})
            installed = client.rpc(
                "domain.install",
                {"archive": raw, "approved_review_digest": reviewed["review_digest"]},
            )
            client.rpc(
                "domain.activate",
                {
                    "digest": installed["digest"],
                    "epoch": client.rpc("query.domain.active")["epoch"],
                },
            )
            with ZipFile(args.archive) as archive:
                records = [
                    json.loads(archive.read(name))
                    for name in archive.namelist()
                    if name.startswith("configurations/") and name.endswith(".json")
                ]
            write(out / "sources.json", records)
            write(out / "active.json", client.rpc("query.domain.active"))
        sources = json.loads((out / "sources.json").read_text())
        harnesses = harness_ids or {
            row["harness_ref"] for row in sources if row.get("type") == "capability"
        }

        def prepare(h):
            try:
                Client(url, timeout=600).rpc("runtime.prepare_harness", {"id": h})
                print("prepared", h, flush=True)
            except RuntimeError as e:
                print("runtime error", h, str(e), flush=True)
                raise

        if args.resume:
            installed = installed_harnesses(client, harnesses)
            print("resumed", sorted(installed), flush=True)
            absent = set(harnesses) - installed
            if absent:
                print("no installation receipt", sorted(absent), flush=True)
        else:
            with ThreadPoolExecutor(2) as pool:
                list(pool.map(prepare, sorted(harnesses)))
        write(out / "ready.json", {"url": url, "pid": child.pid})
        print("ready", out, flush=True)
        until = time.monotonic() + args.seconds
        while (
            child.poll() is None
            and time.monotonic() < until
            and not (out / "stop").exists()
        ):
            time.sleep(1)
    finally:
        (out / "ready.json").unlink(missing_ok=True)
        (out / "stop").unlink(missing_ok=True)
        stop_probe_host(child, cleanup)
        if extra and (out / "finished").is_file():
            (out / "publisher.ed25519.pem").unlink(missing_ok=True)
        if (
            cleanup is not None
            and out.is_relative_to(TRIALS)
            and (out / "sources.json").is_file()
            and (out / "active.json").is_file()
        ):
            count = clean_session_credentials(
                out, args.auth.resolve(), created_after_ns=started_ns
            )
            print("Removed session copies", count, flush=True)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--host", type=Path, required=True)
    p.add_argument("--archive", type=Path, required=True)
    p.add_argument("--credentials", type=Path, required=True)
    p.add_argument("--auth", type=Path, default=Path.home() / ".codex/auth.json")
    p.add_argument(
        "--publish-sample",
        action="store_true",
        help="Trust a private, ephemeral signer for construction-daily in this test dataset only",
    )
    p.add_argument("--resume", action="store_true")
    p.add_argument("--seconds", type=int, default=5400)
    p.add_argument(
        "--harness",
        action="append",
        help="Limit preparation to a specific Harness revision. Repeat as needed.",
    )
    args = p.parse_args()
    start(args.output.resolve(), args, harness_ids=set(args.harness or []))
