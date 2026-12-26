"""Opt-in OCR selection on a disposable project, without external requests.

Read the same public image with real GLM-OCR and the existing synthetic
loopback HTTP provider. Exercise hard locks, resource and disclosure gates.
"""

import argparse
import json
import os
import tempfile
from http.server import ThreadingHTTPServer
from pathlib import Path
from types import SimpleNamespace

from domain_client import Client
from domain_services import uid
from ocr_host import Provider, synthetic_image, upload
from service_ocr import Host, serving


class RevokeBeforeNextBatch(Provider):
    def do_POST(self):
        if self.server.revoke:
            self.server.revoke.write_text('{"projects":{}}')
            self.server.revoke = None
        super().do_POST()


def exercise(host, server):
    server.revoke = None
    client = Client(host.restart(), timeout=90)
    project = client.call(
        "project.create", command_id=uid(), payload={"title": "Runtime inspection"}
    )["id"]
    scope = {"project_id": project}
    pin = upload(client, scope, synthetic_image())
    common = {
        "deployment": "local",
        "capabilities": ["image-input"],
        "contract": "ocr/1",
        "region": "approved",
        "healthy": True,
        "available": 1,
    }
    local = {
        **common,
        "kind": "local_model",
        "provider": "ocr.local/1",
        "model": "glm-ocr:latest",
        "revision": "1",
        "cost_micros": 0,
        "latency_ms": 2000,
    }
    endpoint = f"http://127.0.0.1:{server.server_port}/ocr"
    process = {
        **common,
        "kind": "ocr_model",
        "provider": "synthetic",
        "model": "fixed-2",
        "revision": "v2",
        "cost_micros": 5,
        "latency_ms": 12,
        "endpoint": endpoint,
        "credential_env": "DEVDESK_OCR_KEY_SERVICE",
    }
    selection = {
        "contract": "ocr/1",
        "regions": ["approved"],
        "capabilities": ["image-input"],
    }
    profile = {
        "label": "Inspection",
        "budget_micros": 5,
        "max_attempts": 1,
        "engines": [local, process],
    }
    profiles = [
        {
            **profile,
            "id": "batch",
            "engines": [process],
            "budget_micros": 65,
            "selection": selection,
        },
        {**profile, "id": "onsite", "selection": {**selection, "strategy": "cost"}},
        {**profile, "id": "fast", "selection": {**selection, "strategy": "latency"}},
        {
            **profile,
            "id": "budget",
            "selection": {**selection, "lock": {"provider": "synthetic"}},
            "budget_micros": 4,
        },
        {
            **profile,
            "id": "busy",
            "selection": selection,
            "engines": [{**process, "available": 0}],
        },
        {
            **profile,
            "id": "locked",
            "selection": {**selection, "lock": {"revision": "retired"}},
        },
        {
            **profile,
            "id": "boundary",
            "selection": {**selection, "regions": ["elsewhere"]},
        },
        {
            **profile,
            "id": "quality",
            "selection": {**selection, "min_quality_bps": 9500},
        },
    ]
    host.config.write_text(json.dumps({"projects": {project: {"profiles": profiles}}}))
    options = client.call(
        "material.process",
        **scope,
        operation="ocr_options",
        materials=[],
        command_id=uid(),
    )
    assert endpoint not in json.dumps(options) and not Provider.events
    revision = options["policy_revision"]
    regions = [{"key": "code", "rect": [0, 0, 0.5, 1]}]

    def read(name, command, crops=regions):
        return client.call(
            "material.process",
            **scope,
            operation="recognize",
            materials=[pin],
            regions=crops,
            command_id=command,
            ocr={"profile": name, "policy_revision": revision},
        )

    def denied(name, message):
        try:
            read(name, uid())
        except RuntimeError as error:
            assert message in str(error), error
            return
        raise AssertionError(f"unexpected OCR dispatch: {name}")

    for name in ("budget", "locked", "boundary", "quality", "busy"):
        denied(name, "ocr_busy" if name == "busy" else "blocked")
    assert not Provider.events
    onsite = read("onsite", uid())
    assert not Provider.events and onsite["usage"]["reserved_micros"] == 0
    command = uid()
    fast = read("fast", command)
    assert fast == read("fast", command) and len(Provider.events) == 1
    assert fast["usage"]["reserved_micros"] == 5
    for result in (onsite, fast):
        assert endpoint not in json.dumps(result)
        row = result["materials"][0]
        assert len(row["attempts"]) == 1 and row["sha256"] == pin["sha256"]
        assert row["regions"][0]["text"].replace(" ", "") == "ALPHA284", row["regions"][
            0
        ]["text"]
    # A single SDK call authorizes up to 12 crops. Revoke during that batch
    # and prove that its successor is never dispatched. Restoring the grant
    # must not permit a retry of the partially billed command.
    previous = host.config.read_text()
    server.revoke = host.config
    command = uid()
    crops = [{"key": f"code-{i}", "rect": [0, 0, 0.5, 1]} for i in range(13)]
    try:
        read("batch", command, crops)
    except RuntimeError as error:
        assert "本批次未派发" in str(error), error
    else:
        raise AssertionError("authorized a new batch after revocation")
    assert len(Provider.events) == 13, len(Provider.events)
    denied("fast", "OCR 配置或授权已变更")
    host.config.write_text(previous)
    try:
        read("batch", command, crops)
    except RuntimeError as error:
        assert "需先核对" in str(error), error
    else:
        raise AssertionError("retried a partially dispatched command")
    assert len(Provider.events) == 13
    return {
        "input": pin["sha256"],
        "real_ocr": onsite["materials"][0]["engine"],
        "simulated_ocr": fast["materials"][0]["engine"],
        "provider_calls": 1,
        "authorized_batch_requests": len(Provider.events) - 1,
        "blocked_after_revocation": True,
        "blocked_unreconciled_retry": True,
        "denied": ["budget", "locked", "boundary", "quality", "busy", "revoked"],
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    os.environ.pop("DEVDESK_TEST_SESSION_COOKIE", None)
    with (
        tempfile.TemporaryDirectory(prefix="inspection-provider-") as tmp,
        serving(ThreadingHTTPServer(("127.0.0.1", 0), RevokeBeforeNextBatch)) as server,
    ):
        host = Host(args, Path(tmp), SimpleNamespace(token="synthetic-test-key"))
        try:
            result = exercise(host, server)
        finally:
            host.close()
    summary = json.dumps(result, ensure_ascii=False, indent=2)
    (args.out / "providers.json").write_text(summary + "\n")
    print(summary)
