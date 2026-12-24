#!/usr/bin/env python3
"""Start and stop a release Host on a disposable dataset, for the benchmark and contract scripts."""

import hashlib
import os
from pathlib import Path
import re
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/entrypoints"))
from domain_client import Client  # noqa: E402,F401  (re-exported to the importers)


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def start(host, dataset, web, output):
    if web is not None:
        index = Path(web) / "index.html"
        if not web or not index.is_file() or not index.stat().st_size:
            raise ValueError(f"Missing or empty Web entry point: {index}")
    # The benchmark uses no external credential or developer .env. The documented
    # fixture is quiescent and runs from a different working directory.
    environment = {key: value for key, value in os.environ.items()
                   if not key.startswith(("GH_", "GITHUB_", "DEVDESK_"))
                   and not key.endswith(("_TOKEN", "_API_KEY"))}
    gh_config = output / "gh-config"
    gh_config.mkdir(exist_ok=True)
    environment.update(GH_CONFIG_DIR=str(gh_config), GH_PROMPT_DISABLED="1")
    if os.environ.get("DEVDESK_BENCHMARK_TRACE") == "1":
        environment["DEVDESK_PERF_LOG"] = "1"
    log_path = output / "host.log"
    web_args = ["--web-dir", str(web)] if web is not None else []
    with log_path.open("w") as log:
        process = subprocess.Popen(
            [str(host), "--data", str(dataset), *web_args,
             "--host", "127.0.0.1", "--port", "0"],
            cwd=output, env=environment, stdout=log, stderr=log)
        try:
            deadline = time.monotonic() + 25
            while time.monotonic() < deadline and process.poll() is None:
                found = re.search(r"http://127\.0\.0\.1:[1-9]\d*", log_path.read_text())
                if found:
                    return process, found.group()
                time.sleep(.05)
            raise RuntimeError(f"release Host did not start. See {output / 'host.log'}")
        except BaseException:
            stop(process)
            raise


def stop(process):
    if process.poll() is not None:
        return
    process.terminate()
    try:
        process.wait(timeout=15)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()
