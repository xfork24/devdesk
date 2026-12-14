"""Offline P5 A11/A27 probes on two existing exports. No Host, model or live data access."""

import argparse
import base64
import copy
import hashlib
import io
import json
import os
import sys
import zipfile
from importlib import import_module
from pathlib import Path

from jsonschema import Draft202012Validator
from openpyxl import load_workbook

TOPICS = {
    "sources",
    "processing",
    "delivery",
    "exceptions",
    "engineering",
    "validation",
}


def digest(data):
    return hashlib.sha256(data).hexdigest()


def schema(archive, name):
    with zipfile.ZipFile(archive) as z:
        key = f"configurations/delivery_type/domain-onboarding.{name}-v1.json"
        return json.loads(z.read(key))["data"]["content_schema"]


def review(value, contracts):
    # These are the actual emitted Delivery schemas. H1 also runs a distinct
    # server-side checklist against the exact independent reviewer output.
    audit, h1 = value["audit"]["findings"], value["data"]
    assert value["audit"]["ready"] and h1["complete"] and not h1["open"]
    assert {row["topic"] for row in audit["checks"]} == TOPICS
    assert {row["topic"] for row in h1["coverage"]} == TOPICS
    assert {x["id"]: x["topic"] for x in audit["missing"]} == {
        x["id"]: x["topic"] for x in h1["resolutions"]
    }
    rejected = {}

    def deny(name, doc, mutation):
        item = copy.deepcopy(doc)
        mutation(item)
        contract = contracts["audit" if doc is audit else "requirements"]
        errors = list(contract.iter_errors(item))
        assert errors, f"Delivery accepted {name}"
        rejected[name] = [
            {"path": list(e.absolute_path), "rule": e.validator} for e in errors
        ]

    contracts["audit"].validate(audit)
    contracts["requirements"].validate(h1)
    for item in h1["coverage"]:
        topic = item["topic"]

        def row(doc, key, topic=topic):
            return next(x for x in doc[key] if x["topic"] == topic)

        deny(topic + ".missing", h1, lambda d: d["coverage"].remove(row(d, "coverage")))
        deny(topic + ".empty", h1, lambda d: row(d, "coverage").update(resolution=""))
        deny(topic + ".unsupported", h1, lambda d: row(d, "coverage").pop("evidence"))
        deny(topic + ".unreviewed", audit, lambda d: row(d, "checks").pop("evidence"))
    deny("unanswered", h1, lambda d: d.update(open=["失败由谁补正？"]))
    deny("incomplete", h1, lambda d: d.update(complete=False))
    deny("counterexamples", audit, lambda d: d.update(counterexamples=[]))
    deny("missing impact", audit, lambda d: d["missing"][0].pop("impact"))
    deny("missing resolution", h1, lambda d: d["resolutions"][0].pop("resolution"))
    return rejected


def inspect_preview(runtime, row, sample_dir, actual):
    h1 = row["data"]
    materials = []
    for ref in h1["materials"]:
        name = ref["name"]
        assert name in ("工程量.xlsx", "人工.xlsx")
        original = actual(sample_dir / name)
        assert digest(original) == ref["sha256"]
        materials.append(
            {
                "name": name,
                "sha256": digest(original),
                "content_base64": base64.b64encode(original).decode(),
            }
        )
    request = {
        "operation": "preview",
        "plan": h1["plan"],
        "day": h1["day"],
        "materials": materials,
    }
    good = runtime.process(copy.deepcopy(request))
    assert good["samples"][0]["values"][-3:] == ["30", "12", "2.50"]
    negative = {}

    def deny(name, mutate, code=None):
        candidate = copy.deepcopy(request)
        mutate(candidate)
        try:
            runtime.process(candidate)
        except runtime.Invalid as error:
            detail = error.details
            if code:
                assert detail["code"] == code, (name, detail)
            negative[name] = detail
        else:
            raise AssertionError("accepted invalid preview " + name)

    for pos in range(2):
        deny(
            f"source-{pos}-unit",
            lambda r, i=pos: r["plan"]["sources"][i].pop("unit"),
            "invalid_plan",
        )
    deny("scale", lambda r: r["plan"]["compute"].pop("scale"), "invalid_plan")
    deny("mixed units", lambda r: r["plan"]["compute"].update(op="add"), "invalid_plan")
    deny(
        "empty unit", lambda r: r["plan"]["sources"][1].update(unit=""), "invalid_plan"
    )
    deny("one file", lambda r: r["materials"].pop())
    deny("stale date", lambda r: r.update(day="2026-12-13"))
    deny("swapped roles", lambda r: r["materials"].reverse())

    def change_unit(r, update_digest):
        doc = r["materials"][0]
        book = load_workbook(io.BytesIO(base64.b64decode(doc["content_base64"])))
        src = r["plan"]["sources"][0]
        sheet = book[src["sheet"]]
        header = src.get("header", 1)
        col = next(
            cell.column for cell in sheet[header] if cell.value == src["unit_column"]
        )
        cell = sheet.cell(header + 1, col)
        assert cell.value == src["unit"]
        cell.value = "kg"
        buf = io.BytesIO()
        book.save(buf)
        book.close()
        data = buf.getvalue()
        doc["content_base64"] = base64.b64encode(data).decode()
        if update_digest:
            doc["sha256"] = digest(data)

    deny("file bytes changed", lambda r: change_unit(r, False))
    deny("revised units", lambda r: change_unit(r, True))
    assert "单位" in negative["revised units"]["message"]
    assert "2" in negative["revised units"]["location"]
    # No durable write. Verify unchanged sealed input after every copy is discarded.
    assert runtime.process(request) == good
    return {"preview": good, "rejections": negative}


def independent(snapshot, decision, exported):
    run = snapshot["runtime"]
    steps = {s["step"]: s for s in run["steps"]}
    reviewer, analyst = steps["audit"], steps["requirements"]
    assert run["root_instance_id"] == decision["instance_id"]
    assert (
        reviewer["agent_revision_id"].rsplit(":", 1)[0]
        != analyst["agent_revision_id"].rsplit(":", 1)[0]
    )
    assert reviewer["session_id"] != analyst["session_id"]
    assert reviewer["status"] == analyst["status"] == "completed"
    assert reviewer["id"] == exported["execution_id"]
    assert (
        analyst["id"] == decision["execution_id"]
        and analyst["outputs"]["result"] == decision["output"]
    )
    assert (
        exported["value"]
        == analyst["inputs"]["findings"]
        == decision["audit"]["findings"]
    )
    return {
        "source": run["root_instance_id"],
        "plan": run["active_plan_revision_id"],
        "reviewer": reviewer["agent_revision_id"],
        "analyst": analyst["agent_revision_id"],
        "audit_output": reviewer["outputs"]["result"],
        "h1_output": decision["output"],
        "unchanged_handoff": True,
    }


def rework_trace(previous, current, controller):
    """Two actual exports. A retried step does not prove the plan graph changed."""
    old, new = previous["runtime"], current["runtime"]
    assert (
        controller["root_instance_id"]
        == old["root_instance_id"]
        == new["root_instance_id"]
    )
    assert controller["role_ref"] == new["plan"]["document"]["orchestrator_role_ref"]
    assert old["active_plan_revision_id"] == new["active_plan_revision_id"]
    assert old["plan"]["document"] == new["plan"]["document"]
    before = {x["step"]: x for x in old["steps"]}
    after = {x["step"]: x for x in new["steps"]}
    preserved = {}
    for name in ("interview", "design", "audit", "requirements"):
        prior, final = before[name], after[name]
        assert prior["status"] == final["status"] == "completed"
        assert prior["outputs"]["result"] and prior["input_digest"]
        fields = ("id", "session_id", "turn_id", "input_digest", "outputs")
        assert all(prior[field] == final[field] for field in fields)
        preserved[name] = {key: final[key] for key in fields}
    tried, again = before["implement"], after["implement"]
    assert tried["status"] == "failed" and tried["id"] != again["id"]
    assert again["status"] == "awaiting_acceptance" and again["outputs"]["result"]
    assert any(
        row["type"] == "workflow_execution_history"
        and row["data"]["id"] == tried["id"]
        and row["data"]["status"] == tried["status"]
        for row in current["history"]
    )
    return {
        "plan_changed": False,
        "preserved": preserved,
        "failed_implementation": tried["id"],
        "next_implementation": again["id"],
        "actual_status": again["status"],
    }


def main():
    assert __debug__
    os.umask(0o077)
    p = argparse.ArgumentParser()
    for k in ("review", "public", "sdk", "archive", "out"):
        p.add_argument("--" + k, type=Path, required=True)
    args = p.parse_args()
    assert not args.out.exists()
    sys.path.insert(0, str(args.sdk.resolve() / "lib/materials"))
    runtime = import_module("run")
    assert Path(runtime.__file__).resolve().is_relative_to(args.sdk.resolve())
    fingerprints = {}

    def read(path):
        data = path.read_bytes()
        fingerprints[str(path)] = digest(data)
        return data

    def exported(path):
        return json.loads(read(args.review / path))

    result = {"inputs": fingerprints, "cases": {}}
    schemas = {}
    read(args.archive)
    for name in ("audit", "requirements"):
        contract = schema(args.archive, name)
        Draft202012Validator.check_schema(contract)
        schemas[name] = Draft202012Validator(contract)
    for file in ("run.py", "inputs.py", "report.py", "plan.schema.json"):
        read(args.sdk / "lib/materials" / file)
    for label, path, samples in (
        ("J1", "j1/h1-before.json", args.public),
        (
            "J2",
            "engineering/review-first-H1.json",
            args.review / "engineering/baseline",
        ),
    ):
        (row,) = exported(path)["decisions"]
        case = {
            "frozen_output": row["output"],
            "schema": review(row, schemas),
            **inspect_preview(runtime, row, samples, read),
        }
        if label == "J2":
            snapshot = exported("engineering/first-question/source-view.json")
            audit = next(
                s for s in snapshot["runtime"]["steps"] if s["step"] == "audit"
            )
            identifier = audit["outputs"]["result"]
            assert len(identifier) == 36 and "/" not in identifier
            case["evidence"] = independent(
                snapshot, row, exported(f"engineering/audit-{identifier}.json")
            )
            case["rework"] = rework_trace(
                exported("engineering/failed-r3/source-view.json"),
                snapshot,
                exported("engineering/failed-r3/orchestration.json")["data"],
            )
        result["cases"][label] = case
        print(
            label,
            "rejected",
            len(case["schema"]),
            "Delivery,",
            len(case["rejections"]),
            "preview, unchanged",
            case["frozen_output"],
        )
    assert all(digest(Path(k).read_bytes()) == v for k, v in fingerprints.items())
    with args.out.open("x", encoding="utf-8") as file:
        json.dump(result, file, ensure_ascii=False, indent=2)


if __name__ == "__main__":
    main()
