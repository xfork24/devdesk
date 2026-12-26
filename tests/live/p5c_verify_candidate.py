#!/usr/bin/env python3
"""Measure and compare the exact release binaries before an isolated P5c adoption."""

import argparse
import base64
from contextlib import contextmanager
import hashlib
import ipaddress
import json
import os
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import Request, urlopen
import re
import statistics
import subprocess
import time
from uuid import UUID, uuid4

from p5a_repository_delivery import Client, DOMAIN, read, save
from p5c_platform_improvement import PROPOSER, ROLE, WORKFLOW

REQUIRED_TARGETS = {"workflow", "skill", "platform"}
COMPATIBILITY_FIELDS = ("protocol_version", "domain_protocol", "package_format", "platform_handlers",
                        "extensions", "core_inputs", "rpc", "harness", "sandbox", "conversations")


def cli(binary, option, output=None):
    raw = subprocess.check_output([binary, "capabilities", option], timeout=15)
    if output is not None:
        output.write_bytes(raw)
    return json.loads(raw)


@contextmanager
def start(binary, output, prefix=(), env=None):
    output.mkdir(parents=True, exist_ok=False)
    log = output / "host.log"
    with log.open("w") as stream:
        process = subprocess.Popen([*prefix, binary, "--host", "127.0.0.1", "--port", "0", "--data", str(output / "data")],
                                   stdout=stream, stderr=stream, env=env)
    try:
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline and process.poll() is None:
            address = re.search(r"http://127\.0\.0\.1:[1-9]\d*", log.read_text())
            if address:
                client = Client(address.group())
                save(output / "process.json", {"pid": process.pid, "address": client.url,
                                               "authentication": "local operator session cookie"})
                yield client
                return
            time.sleep(.1)
        raise TimeoutError(log)
    finally:
        if process.poll() is None:
            process.terminate()
            process.wait(timeout=30)


def read_bytes(client, detail):
    with client.http.open(client.url + ("/capabilities?detail=1" if detail else "/capabilities"), timeout=5) as response:
        return response.read()


def capture(client, path, detail):
    with client.http.open(client.url + ("/capabilities?detail=1" if detail else "/capabilities"), timeout=5) as response:
        assert response.status == 200
        payload = response.read()
    path.write_bytes(payload)
    return json.loads(payload)


def unauthenticated(client, detail):
    try:
        response = urlopen(client.url + ("/capabilities?detail=1" if detail else "/capabilities"), timeout=5)
    except HTTPError as error:
        response = error
    with response:
        return response.status, response.headers.get_content_type(), response.read().decode()


def observed_host_lifecycle(client, path):
    request = Request(client.url + "/setup", data=b"{}", headers={"Content-Type": "application/json"})
    try:
        client.http.open(request, timeout=5).close()
    except HTTPError as error:
        with error:
            payload = error.read()
            path.write_bytes(payload)
            result = json.loads(payload)
            assert error.status == 400 and result["code"] == "invalid_params"
            return result["lifecycle"]
    raise AssertionError("Setup without a path unexpectedly succeeded")


def except_descriptor(value):
    return {key: item for key, item in value.items() if key != "agent_improvement"}


def http_compatibility_envelope(value):
    compared = except_descriptor(value)
    lifecycle = dict(compared["lifecycle"])
    instance = lifecycle.pop("instance_id")
    identity = UUID(instance)
    assert identity.version == 4 and str(identity) == instance
    compared["lifecycle"] = lifecycle
    return compared


def rpc_rejection(invoke):
    try:
        invoke()
    except RuntimeError as error:
        method, code, message = str(error).split(": ", 2)
        return {"method": method, "code": code, "message": message}
    raise AssertionError("RPC unexpectedly accepted a rejected compatibility case")


def project_compatibility(client, archive, policy, output):
    domain_review = client.rpc("domain.review", {"archive": archive})
    installed = client.rpc("domain.install", {"archive": archive, "approved_review_digest": domain_review["review_digest"]})
    active = client.rpc("domain.activate", {"digest": installed["digest"], "epoch": client.rpc("query.domain.active")["epoch"]})
    client.domain_epoch = active["epoch"]
    project = client.rpc("domain.project.create", {"epoch": active["epoch"], "command_id": str(uuid4()),
                                                   "title": "P5c compatibility fixture"})
    client.open(project["id"])
    owner = client.rpc("query.workspace")["active_project"]
    bindings = read(DOMAIN / "catalog/defaults.json")["role_agent_bindings"]
    selection = client.command("project.configuration.update", project["id"], owner["revision"], {
        "workflow_ref": WORKFLOW, "role_agent_bindings": {**bindings, ROLE: PROPOSER}, "orchestration": {"mode": "rust"},
    })
    empty = client.rpc("query.workflow_improvement")
    assert empty == {"revision": 0}
    command_id = str(uuid4())
    configured = client.command("workflow.improvement.configure", project["id"], 0, policy, command_id)
    found = client.rpc("query.workflow_improvement")
    assert configured["revision"] == found["revision"] == 1 and configured["policy"] == found["data"]
    assert found["data"]["enabled"] and found["data"]["selection_ref"] == selection["id"]
    # The two isolated projects have distinct identifiers and command receipts.
    # Verify each binding against its own input before comparing the shared policy.
    delegation = dict(found["data"]["delegation"])
    assert delegation.pop("project_id") == project["id"]
    digest = hashlib.sha256(json.dumps(command_id).encode()).hexdigest()
    assert delegation.pop("command_context") == f"command-context:{digest}"
    assert json.loads(delegation.pop("request_digest")) == [
        "workflow.improvement.configure", project["id"], 0, policy,
    ]
    assert delegation["configured_revision"] == configured["revision"]
    stale = rpc_rejection(lambda: client.command("workflow.improvement.configure", project["id"], 0, policy))
    assert stale["code"] == "revision_conflict" and client.rpc("query.workflow_improvement") == found
    missing = client.rpc("query.workflow_improvement", {"id": "workflow_improvement_request:unavailable"})
    assert missing == {"revision": 0}
    save(output, {"installed_package": installed["digest"], "project_id": project["id"], "empty": empty,
                  "command_id": command_id, "selection_id": selection["id"],
                  "configured": configured, "readback": found, "stale_update": stale, "missing_request": missing})
    comparable = {key: value for key, value in found["data"].items() if key != "selection_ref"}
    comparable["delegation"] = delegation
    return {"policy": comparable,
            "stale_update": stale, "missing_request": missing}


def descriptor(value):
    item = value["agent_improvement"]
    assert type(item["schema_version"]) is int and item["schema_version"] == 1
    assert set(item["targets"]) >= REQUIRED_TARGETS
    return item


def percentile(values, p):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, (len(ordered) * p + 99) // 100 - 1)]


def benchmark(origin, candidate, detail, read_sample=read_bytes, *, gate=True):
    samples = {"baseline": [], "candidate": []}
    sizes = {"baseline": [], "candidate": []}
    for index in range(210):
        ordered = (("baseline", origin), ("candidate", candidate))
        if index % 2:
            ordered = tuple(reversed(ordered))
        for name, client in ordered:
            start_time = time.perf_counter_ns()
            payload = read_sample(client, detail)
            data = json.loads(payload)
            assert data["domain_protocol"] and bool(data.get("discovery")) == detail
            if index >= 10:
                samples[name].append((time.perf_counter_ns() - start_time) / 1_000_000)
                sizes[name].append(len(payload))
    summary = {key: {"samples": len(ms), "p50_ms": statistics.median(ms), "p95_ms": percentile(ms, 95),
                     "median_response_bytes": statistics.median(sizes[key])}
               for key, ms in samples.items()}
    budget = summary["baseline"]["p95_ms"] * 1.20 + 1.0 if gate else None
    return {"summary": summary, "p95_budget_ms": budget,
            "measured_ms": samples, "response_bytes": sizes, "warmup_requests_per_host": 10,
            "passed": summary["candidate"]["p95_ms"] <= budget if gate else None}


def cli_bytes(binary, detail, prefix=(), env=None):
    return subprocess.check_output([*prefix, binary, "capabilities", "--describe" if detail else "--print"], env=env, timeout=15)


def without_external_network(baseline, candidate, output):
    policy = "(version 1)(allow default)(deny network*)"
    local = (policy + '(allow network-bind (local ip "localhost:*"))'
             '(allow network-inbound (local ip "localhost:*"))'
             '(allow network-outbound (remote ip "localhost:*"))')
    for label, binary in (("baseline", baseline), ("candidate", candidate)):
        with start(binary, output / label, ["sandbox-exec", "-p", local]) as client:
            for name, detail in (("lightweight", False), ("detailed", True)):
                http = capture(client, output / label / f"http-{name}.json", detail)
                raw = cli_bytes(binary, detail, ["sandbox-exec", "-p", policy])
                (output / label / f"cli-{name}.json").write_bytes(raw)
                cli_response = json.loads(raw)
                assert bool(http.get("discovery")) == bool(cli_response.get("discovery")) == detail
                if label == "candidate" and detail:
                    assert descriptor(http) == descriptor(cli_response)
    result = {"cli_policy": policy, "http_policy": local, "all_four_modes_passed_for_both_binaries": True}
    save(output / "RESULT.json", result)
    return result


def socket_observations(baseline, candidate, output, observer):
    def environment(log):
        return {**os.environ, "DYLD_INSERT_LIBRARIES": str(observer.resolve()), "P5C_SOCKET_OBSERVATION": str(log.resolve())}

    def outgoing(events):
        return [event for event in events
                if event.split()[0] in {"connect", "connectx"} or not ipaddress.ip_address(event.split()[1]).is_loopback]

    observed = {}
    for label, binary in (("baseline", baseline), ("candidate", candidate)):
        directory = output / label
        host_log = directory / "socket-operations.txt"
        observed[label] = {}
        with start(binary, directory, env=environment(host_log)) as client:
            assert host_log.read_text().splitlines()[0] == "observer_loaded"
            for mode, detail in (("lightweight", False), ("detailed", True)):
                end = host_log.stat().st_size
                capture(client, directory / f"http-{mode}.json", detail)
                http_events = host_log.read_bytes()[end:].decode().splitlines()
                assert http_events and outgoing(http_events) == [], http_events
                cli_log = directory / f"cli-{mode}-socket-operations.txt"
                raw = cli_bytes(binary, detail, env=environment(cli_log))
                assert bool(json.loads(raw).get("discovery")) == detail
                before, *cli_events = cli_log.read_text().splitlines()
                assert before == "observer_loaded" and cli_events == [], cli_events
                observed[label][mode] = {"host_http_socket_operations": http_events, "cli_socket_operations": cli_events}
    result = {"method": "Darwin socket-library interposition; bracket one authenticated request after startup",
              "observations": observed, "outgoing_connections_or_external_sends_observed": False}
    save(output / "RESULT.json", result)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--legacy-package", type=Path, required=True)
    parser.add_argument("--unsupported-package", type=Path, help="Older package that both binaries should reject identically")
    parser.add_argument("--trial", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--release-matrix", action="store_true",
                        help="Also measure both CLI modes and verify all four modes with external network disabled on macOS")
    parser.add_argument("--network-observer", type=Path, help="Locally audited Darwin socket interposition library")
    args = parser.parse_args()
    with start(args.baseline, args.output / "baseline") as origin, start(args.candidate, args.output / "candidate") as candidate:
        before = capture(origin, args.output / "original-scene-baseline.json", True)
        after = capture(candidate, args.output / "original-scene-candidate.json", True)
        assert "agent_improvement" not in before, before.get("agent_improvement")
        selected = descriptor(after)
        old_detail = cli(args.baseline, "--describe", args.output / "held-out-baseline-cli-detail.json")
        new_detail = cli(args.candidate, "--describe", args.output / "held-out-candidate-cli-detail.json")
        assert descriptor(new_detail) == selected
        assert "agent_improvement" not in old_detail
        assert except_descriptor(old_detail) == except_descriptor(new_detail)
        assert cli(args.baseline, "--print") == cli(args.candidate, "--print"), "Lightweight CLI contract changed"
        observed_lifecycle = {}
        unauthenticated_responses = {}
        for detail in (False, True):
            label = "detail" if detail else "lightweight"
            old = capture(origin, args.output / f"held-out-baseline-http-{label}.json", detail)
            new = capture(candidate, args.output / f"held-out-candidate-http-{label}.json", detail)
            assert all(old[key] == new[key] for key in COMPATIBILITY_FIELDS)
            assert http_compatibility_envelope(old) == http_compatibility_envelope(new), "Existing discovery envelope changed"
            assert old["lifecycle"] == before["lifecycle"] and new["lifecycle"] == after["lifecycle"]
            observed_lifecycle[label] = {"baseline": old["lifecycle"], "candidate": new["lifecycle"]}
            old_error, new_error = unauthenticated(origin, detail), unauthenticated(candidate, detail)
            assert old_error == new_error, "Unauthenticated behavior changed"
            unauthenticated_responses[label] = {"baseline": old_error, "candidate": new_error}
            if not detail:
                assert "agent_improvement" not in new
            else:
                assert descriptor(new) == selected
        assert before["lifecycle"]["instance_id"] != after["lifecycle"]["instance_id"]
        assert observed_host_lifecycle(origin, args.output / "held-out-baseline-setup-response.json") == before["lifecycle"]
        assert observed_host_lifecycle(candidate, args.output / "held-out-candidate-setup-response.json") == after["lifecycle"]
        save(args.output / "held-out-http-lifecycle.json", observed_lifecycle)
        save(args.output / "held-out-unauthenticated.json", unauthenticated_responses)
        unscoped = {}
        for method in ("query.workflow_improvement", "workflow.improvement.configure"):
            received = rpc_rejection(lambda: origin.rpc(method))
            assert received == rpc_rejection(lambda: candidate.rpc(method))
            unscoped[method] = received
        save(args.output / "unscoped-rpc.json", unscoped)
        legacy = base64.b64encode(args.legacy_package.read_bytes()).decode()
        old_review = origin.rpc("domain.review", {"archive": legacy})
        new_review = candidate.rpc("domain.review", {"archive": legacy})
        assert old_review["review_digest"] and new_review["review_digest"]
        save(args.output / "legacy-review.json", {"baseline": old_review, "candidate": new_review})
        if args.unsupported_package:
            denied = {"archive": base64.b64encode(args.unsupported_package.read_bytes()).decode()}
            rejected = rpc_rejection(lambda: origin.rpc("domain.review", denied))
            assert rejected == rpc_rejection(lambda: candidate.rpc("domain.review", denied))
            assert rejected["code"] == "domain_protocol_unsupported", rejected
            save(args.output / "unsupported-package-rejection.json", rejected)
        reports = {name: benchmark(origin, candidate, detail)
                   for name, detail in (("lightweight", False), ("detailed", True))}
        if args.release_matrix:
            reports.update({name: benchmark(args.baseline, args.candidate, detail, cli_bytes, gate=False)
                            for name, detail in (("cli_lightweight", False), ("cli_detailed", True))})
        archive = base64.b64encode((args.trial / "software-development-p5c.zip").read_bytes()).decode()
        policy = read(args.trial / "policy.json")["policy"]
        origin_contract = project_compatibility(origin, archive, policy, args.output / "baseline-project-compatibility.json")
        candidate_contract = project_compatibility(candidate, archive, policy, args.output / "candidate-project-compatibility.json")
        assert origin_contract == candidate_contract
        result = {"commit": args.commit, "baseline_sha256": hashlib.sha256(args.baseline.read_bytes()).hexdigest(),
                  "candidate_sha256": hashlib.sha256(args.candidate.read_bytes()).hexdigest(),
                  "original_gap_reproduced": True, "candidate_descriptor": selected,
                  "holdout_lightweight_compatible": True, "legacy_package_accepted": True, "project_rpc_compatible": True,
                  "performance": reports, "passed": all(report["passed"] is not False for report in reports.values())}
        if args.release_matrix:
            result["without_external_network"] = without_external_network(args.baseline, args.candidate,
                                                                           args.output / "offline-matrix")
        if args.network_observer:
            result["network_observations"] = socket_observations(args.baseline, args.candidate,
                                                                 args.output / "network-observations", args.network_observer)
        save(args.output / "RESULT.json", result)
        assert result["passed"], reports


if __name__ == "__main__":
    main()
