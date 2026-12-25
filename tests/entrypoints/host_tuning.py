"""Save and restart against one private dataset. No workload generator or Docker needed."""
import http.cookiejar
import json
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import urllib.request
from contextlib import contextmanager


@contextmanager
def isolated_host(binary, root, setup):
    key = secrets.token_hex(32)
    env = {**os.environ, "DEVDESK_ACCESS_TOKEN": key, "DEVDESK_SERVICE_CONCURRENCY": "7", "DEVDESK_PERF_LOG": "1"}
    dataset = root / "data"
    args = ["--setup"] if setup else ["--data", str(dataset)]
    with (root / "trace.log").open("w") as trace, subprocess.Popen(
        [binary, "--port", "0", *args], cwd=root, env=env, stdout=subprocess.PIPE, stderr=trace, text=True
    ) as child:
        try:
            origin = next(line.strip() for line in child.stdout if line.startswith("http://"))
            client = urllib.request.build_opener(
                urllib.request.ProxyHandler({}), urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar())
            )

            def request(path, body=None):
                data = json.dumps(body).encode() if body is not None else None
                req = urllib.request.Request(origin + path, data, {"Content-Type": "application/json"})
                with client.open(req, timeout=20) as response:
                    return json.load(response)

            request("/session", {"access_token": key})
            if setup:
                state = request("/capabilities")["lifecycle"]
                request("/setup", {"command_id": "open", "instance_id": state["instance_id"],
                                   "expected_revision": state["revision"], "path": str(dataset)})

            def rpc(method, params=None):
                reply = request("/rpc", {"jsonrpc": "2.0", "id": 1, "method": method, "params": params or {}})
                assert "error" not in reply, reply
                return reply["result"]

            yield rpc, request
        finally:
            child.terminate()
            try:
                child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                child.kill()
                raise
            assert child.returncode == 0, child.returncode


def run(binary):
    with tempfile.TemporaryDirectory(prefix="devdesk-host-tuning-") as directory:
        root = Path(directory)
        with isolated_host(binary, root, False) as (rpc, request):
            settings = rpc("query.settings")
            view = settings["host_tuning"]
            assert view["active"] == view["saved"] and view["active"]["service_slots"] == 7
            assert view["recommended"]["service_slots"] == 8
            guard = [v for v in settings["versions"] if v["resource"]["id"] == "host_tuning"]
            profile = dict(project_readers=7, project_submitters=3, host_connections=88,
                           statement_cache=80, busy_ms=31, background_jobs=9, service_slots=12,
                           service_tick_ms=150, ledger_backoff_us=3000, worker_total=18,
                           worker_per_entry=5, worker_idle_seconds=66, worker_calls=350)
            rpc("settings.update", {"command_id": "tune", "preconditions": guard, "payload": {"host_tuning": profile}})
            pending = rpc("query.ui_bootstrap")["host_tuning"]
            assert pending["active"] == view["active"] and pending["saved"] == profile
            assert request("/capabilities")["worker"]["pool"]["max_per_package"] == 7
        for setup in (False, True):
            with isolated_host(binary, root, setup) as (rpc, request):
                view = rpc("query.settings")["host_tuning"]
                assert view["active"] == view["saved"] == profile
                assert rpc("query.ui_bootstrap")["host_tuning"] == view
                pool = request("/capabilities")["worker"]["pool"]
                assert pool["max_total"] == 18 and pool["max_per_package"] == 5
                assert pool["idle_seconds"] == 66 and pool["max_calls_per_worker"] == 350
                rpc("project.create", {"command_id": f"create-{setup}", "payload": {"title": f"Pool {setup}"}})
            records = [json.loads(line) for line in (root / "trace.log").read_text().splitlines()
                       if line.startswith("{") and '"sqlite_configuration"' in line]
            assert any(row["reader_limit"] == 7 and row["submitter_limit"] == 3
                       and row["host_connection_limit"] == 88 and row["busy_handler_limit_ms"] == 31
                       and row["statement_cache"] == 80 for row in records), records
    print("Host tuning save, restart, setup, project pool and worker policy passed")


if __name__ == "__main__":
    run(Path(sys.argv[1]).resolve())
