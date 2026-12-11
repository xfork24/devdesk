#!/usr/bin/env python3
"""Exercise a copied formal Host: preserving update, explicit destructive reset and restart.

The factory catalog is the kernel's own (models, harnesses, sandboxes, tools); the custom
definition the reset removes is a model, so the check needs no domain package."""
import http.cookiejar
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import urllib.request

from pathlib import Path as _Path
import sys as _sys
_sys.path.insert(0, str(_Path(__file__).resolve().parents[1] / "support"))
from host_session import access_payload


def run():
    source = Path(sys.argv[1]).resolve()
    with tempfile.TemporaryDirectory(prefix="devdesk-standalone-templates-") as directory:
        root = Path(directory)
        binary = root / "devdesk-host"
        shutil.copy2(source, binary)
        environment = dict(os.environ)
        environment.pop("DEVDESK_ACCESS_TOKEN", None)

        def start():
            child = subprocess.Popen(
                [str(binary), "--data", str(root / "dataset"), "--port", "0"],
                cwd=root, env=environment, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
            )
            child.stdout.readline()
            url = child.stdout.readline().strip()
            assert url.startswith("http://127.0.0.1:"), child.stderr.read()
            client = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

            def post(path, data):
                return json.load(client.open(urllib.request.Request(
                    url + path, json.dumps(data).encode(), {"Content-Type": "application/json"}
                ), timeout=30))

            post("/session", access_payload(url))

            def rpc(method, params=None):
                response = post("/rpc", {"jsonrpc": "2.0", "id": 1, "method": method, "params": params or {}})
                assert "error" not in response, response
                return response["result"]
            return child, rpc

        child, rpc = start()
        try:
            defaults = rpc("query.configuration_defaults")
            assert "workflow_ref" not in defaults, "the factory catalog carries no domain content"
            model_count = rpc("query.configurations", {"kind": "model", "limit": 100})["total"]
            preferences = {"global_concurrency":3,"default_project_concurrency":6,"default_harness":"dsh"}
            versions = rpc("query.settings")["versions"]
            rpc("settings.update", {"command_id":"settings-before-reset",
                "preconditions":[version for version in versions if version["resource"]["id"] in preferences],
                "payload":preferences})
            custom = rpc("model.create", {"command_id": "custom-model", "payload": {"scope": "global",
                "name": "Standalone custom model",
                "data": {"provider": "openai", "model": "fixture-custom-model", "parameters": {},
                         "capabilities": ["structured-output", "tool-calling"]}}})
            preview = rpc("query.template_reset_preview")
            preserving = rpc("configuration.templates.reset", {"command_id": "preserving-update", "payload": {
                "expected_catalog_generation": preview["generation"],
                "catalog_fingerprint": preview["catalog_fingerprint"], "bundle_hash": preview["bundle_hash"],
                "preserve_custom": True,
            }})
            assert preserving["changed"] is False
            assert custom in rpc("query.configurations", {"kind": "model", "limit": 100})["records"]
            preview = rpc("query.template_reset_preview")
            command = {"command_id": "reset-standalone", "payload": {
                "expected_catalog_generation": preview["generation"],
                "catalog_fingerprint": preview["catalog_fingerprint"], "bundle_hash": preview["bundle_hash"],
            }}
            result = rpc("configuration.templates.reset", command)
            assert result["generation"] == 2
            assert rpc("configuration.templates.reset", command) == result
            current = rpc("query.configurations", {"kind": "model", "limit": 100})
            assert current["total"] == model_count
            assert not any(record["id"] == custom["id"] for record in current["records"])
            history = rpc("query.configurations", {"kind": "model", "include_archived": True, "include_history": True, "limit": 100})
            # The default reset is explicitly destructive. Historical evidence
            # preservation belongs to preserve_custom, checked above.
            assert not any(record["id"] == custom["id"] for record in history["records"])
            restored = rpc("query.configuration_defaults")
            assert restored["model_ref"] == defaults["model_ref"]
            state = rpc("query.workspace")
            assert all(state[key] == value for key, value in preferences.items())
        finally:
            child.terminate()
            child.wait(timeout=15)
        child, rpc = start()
        try:
            assert rpc("query.template_catalog")["generation"] == 2
            assert rpc("query.configuration_defaults")["model_ref"] == restored["model_ref"]
            assert rpc("query.configurations", {"kind": "model"})["total"] == model_count
            preview = rpc("query.template_reset_preview")
            result = rpc("configuration.templates.reset", {"command_id": "repeat-standalone", "payload": {
                "expected_catalog_generation": preview["generation"],
                "catalog_fingerprint": preview["catalog_fingerprint"], "bundle_hash": preview["bundle_hash"],
            }})
            assert result["changed"] is False and result["generation"] == 2
        finally:
            child.terminate()
            child.wait(timeout=15)
    print("PASS standalone templates: preserving update, destructive reset, replay, preferences, restart, no-op")


if __name__ == "__main__":
    run()
