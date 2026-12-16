"""Private loopback Host for the onboarding team RSI exercise. No repository or Git credentials."""

import argparse
import base64
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from zipfile import ZipFile

import rsi_credentials

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tests/live"))
from client import Client
from delivery_target import install_probe_auth, stop_probe_host
from probe_credentials import TRIALS, clean_session_credentials


def write(path, value):
    # A monitor and a reviewed action can both observe the same execution.
    # Keep each complete snapshot atomic without sharing the staging name.
    body = json.dumps(value, ensure_ascii=False, indent=2)
    with tempfile.NamedTemporaryFile(
        "w", encoding="utf-8", dir=path.parent, delete=False
    ) as output:
        temp = Path(output.name)
        try:
            output.write(body)
            output.close()
            temp.replace(path)
        finally:
            temp.unlink(missing_ok=True)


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


def check_restart_bindings(client, out, temporary):
    """Only the bindings this still-running driver created for this data root."""
    if not temporary or client.rpc("query.workspace").get("data_root") != str(
        out / "data/core"
    ):
        raise ValueError("Missing lease for this private Host")
    for item in temporary:
        _, account = rsi_credentials.validate(item, out)
        harness = account.split("-", 1)[0]
        provider = "zai-coding-cn" if harness == "dsh" else harness + "-zai-coding-cn"
        status = client.rpc(
            "credentials.status", {"provider": harness, "model_provider": provider}
        )
        if not status["configured"] or status["reference"] != item:
            raise ValueError("The private provider binding changed during restart")


def start(out, args, *, extra_env=None, harness_ids=None):
    restart_once = getattr(args, "allow_bound_restart", False)
    rotate = getattr(args, "rotate_test_operator", False)
    if rotate and (not restart_once or os.getenv("DEVDESK_VERIFY_ACCESS_TOKEN")):
        raise ValueError("Operator exchange needs two local bootstrap sessions")
    if restart_once and (
        args.resume or not getattr(args, "release_credentials", False)
    ):
        raise ValueError("Bound restart needs this process's fresh release bindings")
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
    if not getattr(args, "release_credentials", False):
        env["DEVDESK_ENV_FILE"] = str(args.credentials.resolve())
    env.update(extra_env or {})
    if rotate:
        if "DEVDESK_ACCESS_TOKEN" in env:
            raise ValueError("The test requires fresh local bootstrap keys")
        env["DEVDESK_OPERATOR_ID"] = "proof-origin"
    extra = []
    publish = getattr(args, "publish_sample", False)
    if publish or getattr(args, "sdk", None):
        sdk = (getattr(args, "sdk", None) or ROOT / "sdk/domain").resolve()
        env.update(
            DEVDESK_SDK=str(sdk), DEVDESK_PYTHON=sys.executable, LANG="en_US.UTF-8"
        )
        if publish and os.getenv("DEVDESK_TRIAL_WEB"):
            for key in (
                "DEVDESK_TRIAL_WEB",
                "DEVDESK_TRIAL_PLAYWRIGHT",
                "DEVDESK_TRIAL_BROWSER_BIN",
                "DEVDESK_TRIAL_ROWS",
            ):
                env[key] = os.environ[key]
        if os.getenv("TESSDATA_PREFIX"):
            env["TESSDATA_PREFIX"] = os.environ["TESSDATA_PREFIX"]
    if publish:
        if not args.resume:
            subprocess.run(
                ["node", sdk / "cli/devdesk-domain.mjs", "keygen"],
                cwd=out,
                check=True,
                stdout=subprocess.DEVNULL,
            )
        env["DEVDESK_DOMAIN_SIGN_KEY"] = str(out / "publisher.ed25519.pem")
    web = getattr(args, "web", None)
    if web or getattr(args, "publish_sample", False):
        extra = ["--web-dir", str((web or ROOT / "web/dist/core").resolve())]
    with args.host.open("rb") as stream:
        binary = hashlib.file_digest(stream, "sha256").hexdigest()
    log = out / "host.log"
    started_ns = time.time_ns()

    def launch():
        with log.open("w") as stream:
            return subprocess.Popen(
                [
                    args.host.resolve(),
                    *extra,
                    "--host",
                    "127.0.0.1",
                    "--port",
                    str(getattr(args, "port", 0)),
                    "--data",
                    str(out / "data"),
                ],
                cwd=out,
                env=env,
                stdout=stream,
                stderr=stream,
            )

    def address():
        for _ in range(300):
            match = re.search(r"http://127\.0\.0\.1:[1-9]\d*", log.read_text())
            if match:
                break
            if child.poll() is not None:
                raise RuntimeError(f"Host launch failed, see {log}")
            time.sleep(0.1)
        if not match:
            raise RuntimeError("Host failed to start")
        return match.group()

    cleanup = None
    temporary = []
    child = launch()
    try:
        url = address()
        if not harness_ids or "builtin-harness-codex-managed:2" in harness_ids:
            cleanup = install_probe_auth(
                out / "data", args.auth.resolve(), resume=args.resume
            )
        client = Client(url)
        if not args.resume:
            if getattr(args, "publish_sample", False):
                publisher = getattr(args, "domain", "construction-daily")
                client.rpc(
                    "domain.trust.add",
                    {
                        "key_id": publisher + "-key",
                        "publisher": publisher,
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
            write(
                out / "release.json",
                {"host_sha256": binary, "archive_sha256": installed["digest"]},
            )
        sources = json.loads((out / "sources.json").read_text())
        harnesses = harness_ids or {
            row["harness_ref"] for row in sources if row.get("type") == "capability"
        }
        if getattr(args, "release_credentials", False):
            rsi_credentials.configure(
                client, out, args.credentials, harnesses, temporary, resume=args.resume
            )
            print("Configured test-only GLM bindings", len(temporary), flush=True)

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
            deferred = getattr(args, "defer_harness", None)
            if deferred and deferred not in harnesses:
                raise ValueError("Cannot defer an unselected Harness")
            with ThreadPoolExecutor(getattr(args, "prepare_workers", 2)) as pool:
                list(pool.map(prepare, sorted(set(harnesses) - {deferred})))
        write(out / "ready.json", {"url": url, "pid": child.pid, "host_sha256": binary})
        print("ready", out, flush=True)
        until = time.monotonic() + args.seconds
        while (
            child.poll() is None
            and time.monotonic() < until
            and not (out / "stop").exists()
        ):
            if restart_once and (out / "restart").is_file():
                restart_once = False
                (out / "restart").unlink()
                check_restart_bindings(client, out, temporary)
                (out / "ready.json").unlink()
                # The outer finally still owns all teardown, even if the
                # replacement child fails to bind, verify or become ready.
                stop_probe_host(child, None)
                if child.poll() is None:
                    raise RuntimeError("Original Host did not stop")
                prior = child.pid
                log.replace(out / "host-before-restart.log")
                with args.host.open("rb") as stream:
                    if hashlib.file_digest(stream, "sha256").hexdigest() != binary:
                        raise ValueError("Host changed before bound restart")
                if rotate:
                    env["DEVDESK_OPERATOR_ID"] = "proof-replacement"
                child = launch()
                old_url = url
                url = address()
                if rotate and old_url == url:
                    raise ValueError("Replacement must use a different local login")
                client = Client(url)
                check_restart_bindings(client, out, temporary)
                write(
                    out / "ready.json",
                    {
                        "url": url,
                        "pid": child.pid,
                        "host_sha256": binary,
                        "prior_pid": prior,
                    },
                )
                print(
                    "Restarted once with original private bindings",
                    child.pid,
                    flush=True,
                )
            time.sleep(1)
    finally:
        (out / "ready.json").unlink(missing_ok=True)
        (out / "stop").unlink(missing_ok=True)
        try:
            stop_probe_host(child, cleanup)
        finally:
            if temporary and child.poll() is not None:
                rsi_credentials.cleanup(out, temporary)
                print("Removed test-only GLM bindings", len(temporary), flush=True)
        if getattr(args, "publish_sample", False) and (out / "finished").is_file():
            (out / "publisher.ed25519.pem").unlink(missing_ok=True)
        if (
            out.is_relative_to(TRIALS)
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
    p.add_argument(
        "--sdk",
        type=Path,
        help="Extracted SDK root for material processing and sample publishing",
    )
    p.add_argument("--web", type=Path, help="Extracted Web Core root")
    p.add_argument("--archive", type=Path, required=True)
    p.add_argument("--credentials", type=Path, required=True)
    p.add_argument(
        "--release-credentials",
        action="store_true",
        help="Provision temporary GLM settings on a fresh private signed macOS Host",
    )
    p.add_argument("--auth", type=Path, default=Path.home() / ".codex/auth.json")
    p.add_argument(
        "--publish-sample",
        action="store_true",
        help="Trust a private, ephemeral signer for construction-daily in this test dataset only",
    )
    p.add_argument("--resume", action="store_true")
    p.add_argument(
        "--rotate-test-operator",
        action="store_true",
        help="Use a new synthetic operator after the one private restart",
    )
    p.add_argument(
        "--allow-bound-restart",
        action="store_true",
        help="Fresh release runs only. Touch restart once to reboot before normal cleanup.",
    )
    p.add_argument(
        "--prepare-workers",
        type=int,
        choices=(1, 2),
        default=2,
        help="Use 1 to avoid concurrent container startup probes on a busy Host.",
    )
    p.add_argument(
        "--defer-harness",
        help="Leave one runtime unprepared for a missing installation check",
    )
    p.add_argument("--seconds", type=int, default=5400)
    p.add_argument(
        "--harness",
        action="append",
        help="Limit preparation to a specific Harness revision. Repeat as needed.",
    )
    args = p.parse_args()
    start(args.output.resolve(), args, harness_ids=set(args.harness or []))
