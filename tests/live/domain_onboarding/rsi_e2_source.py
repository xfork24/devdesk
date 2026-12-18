"""E2 requires an actual A2c reply + service receipt. Only extract method provenance."""

import hashlib
import json
import re
from pathlib import Path

from rsi import Client, read, write
from rsi_host import TRIALS

SUGGESTION = "识别编号时先查前导零"
ROLE = "domain-onboarding.role.analyst:1"
ANALYST = "domain-onboarding.agent.role.analyst.dsh:1"
MODEL = "builtin-model-glm-5-3-flash:1"
DSH = "builtin-harness-dsh-multi-provider:3"
CODEX = "builtin-harness-codex-managed:2"
SERVICE = "domain-onboarding.lifecycle"


def digest(value):
    return hashlib.sha256(
        json.dumps(
            value, ensure_ascii=False, separators=(",", ":"), sort_keys=True
        ).encode()
    ).hexdigest()


def private(directory, prefix):
    folder = Path(directory).absolute()
    if (
        folder.resolve() != folder
        or folder.parent != TRIALS
        or not re.fullmatch(prefix + r"[0-9]{8,12}", folder.name)
    ):
        raise ValueError(
            "Use a dedicated test directory below target/domain-onboarding"
        )
    if folder.exists() and folder.stat().st_mode & 0o077:
        raise ValueError("Expected a private test directory")
    return folder


def loopback(folder):
    url = read(folder / "ready.json")["url"]
    assert re.fullmatch(r"http://127\.0\.0\.1:[1-9]\d*", url)
    client = Client(url)
    assert client.rpc("query.workspace")["data_root"] == str(folder / "data/core")
    return client


def suggestion(trace):
    notes = trace.get("feedback") or {}
    (note,) = [
        s
        for s in notes.values()
        if s["kind"] == "human_suggestion" and s["digest"] == digest(SUGGESTION)
    ]
    assert notes[note["source_id"]] == note
    (decision,) = [
        d
        for d in trace["decisions"]
        if d["interaction_id"] == note["interaction_id"]
        and d["role"] == "requester"
        and d["action"] == "answer"
    ]
    assert decision["prompt_digest"] == note["prompt_digest"]
    assert decision["at"] == note["at"] and decision["subject"]
    assert note["source_id"] == digest(
        [
            trace.get("organization"),
            trace["project_id"],
            trace["request_id"],
            note["interaction_id"],
            decision["subject"],
        ]
    )
    return {
        key: note[key]
        for key in ("source_id", "digest", "interaction_id", "at", "prompt_digest")
    }


def project_trace(client, source, label):
    folder = source / "lifecycle" / label
    rid = read(folder / "request.json")["request_id"]
    sender = read(source / "sender.json")
    trace = client.rpc(
        "service.trace",
        {
            "project_id": sender["project_id"],
            "service": SERVICE,
            "version": 1,
            "request_id": rid,
        },
    )
    assert (
        trace["request_id"] == rid
        and trace["service"] == SERVICE
        and trace["version"] == 1
    )
    assert trace["project_id"] == sender["project_id"]
    (root,) = trace["workflows"]
    participants = [
        row
        for row in trace["participants"].values()
        if row["root"] == root and row["role"] == ROLE and row["step"]
    ]
    assert participants and all(
        row["agent"] == ANALYST and row["model"] == MODEL for row in participants
    )
    (instance,) = {row["instance"] for row in participants}
    assert instance
    evidence = {
        key: trace[key]
        for key in ("project_id", "request_id", "service", "version", "digest")
    }
    evidence.update(
        workflow_id=root,
        agent=ANALYST,
        instance=instance,
        model=MODEL,
        steps=sorted({row["step"] for row in participants}),
    )
    if label == "A":
        evidence["suggestion"] = suggestion(trace)
    else:
        # The successor must be the actual revision request of the same business.
        entities = client.rpc(
            "query.domain.entities",
            {
                "epoch": sender["domain_epoch"],
                "project_id": sender["project_id"],
                "types": ["domain-onboarding.onboarding:3", "domain-onboarding.onboarding:3"],
            },
        )
        (matter,) = [r for r in entities["records"] if r["id"] == rid]
        assert matter["data"]["intent"] == "modify"
        evidence["change_digest"] = digest(matter["data"])
    return evidence


def capture(out, source, label):
    source = private(source, "service-live-")
    evidence = project_trace(loopback(source / "host"), source, label)
    if label == "B":
        prior = read(out / "A.json")
        assert all(
            evidence[k] == prior[k]
            for k in ("project_id", "agent", "instance", "service", "digest")
        )
        assert all(evidence[k] != prior[k] for k in ("request_id", "workflow_id"))
    path = out / (label + ".json")
    if path.exists():
        old = read(path)
        assert all(old[k] == v for k, v in evidence.items() if k != "steps")
        return old
    write(path, evidence)
    return evidence
