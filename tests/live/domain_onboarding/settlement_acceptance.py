"""J2 verify exact archive, source materials and separately authored group results."""

import hashlib
import json
import os
import subprocess
import time
from urllib.error import HTTPError

import intake
from engineering_trial import ROOT, load, write
from report_materials import material
from verify import compare_expected, verify


def holdout_boundary(root, api, source, target, revision):
    """Use exact sealed IDs to check both project ownership and material purpose."""
    assert revision in (1, 2) and source["project_id"] != target["project_id"]
    sealed = load(root / f"sealed-{revision}.json")
    output = sealed["signed"]["output"]
    payload = load(root / ("seal-" + output + ".json"))
    records = []
    for ref in [*payload["materials"], payload["expected"]]:
        assert ref["project_id"] == source["project_id"]
        assert ref["purpose"].startswith("holdout:")
        reasons = {}
        for key, scope, code, message in [
            ("describe", target, "not_found", None),
            ("process", target, "blocked", "请使用当前项目的材料引用"),
            ("use_as_input", source, "blocked", "独立留验材料不可作为普通分析输入"),
        ]:
            try:
                if key == "describe":
                    api.call(
                        "material.describe", **scope, material_id=ref["material_id"]
                    )
                else:
                    api.call(
                        "material.process",
                        **scope,
                        operation="inspect",
                        materials=[ref],
                        command_id=f"isolation-{key}-" + ref["material_id"],
                    )
            except RuntimeError as e:
                failure = e.args[0]
                assert failure["data"]["code"] == code
                assert message is None or message in failure["message"]
                reasons[key] = failure
            else:
                raise AssertionError(f"A sealed material was available to {key}")
        try:
            with api.request("/materials/content", {**target, "reference": ref}):
                raise AssertionError("Engineering could download a holdout")
        except HTTPError as e:
            failure = json.loads(e.read())
            assert e.code == 400 and failure["data"]["code"] == "blocked"
            assert "材料归属不符" in failure["message"]
            reasons["download"] = failure
        records.append(
            {"id": ref["material_id"], "sha256": ref["sha256"], "denials": reasons}
        )
    assert len(records) == 3
    (ticket,) = [
        item["value"]
        for item in load(root / "ticket.json")["items"]
        if item["value"]["request"]["revision"] == revision
    ]
    assert ticket["source_basis"]["output_id"] == output
    public = ticket["request"]["data"]["materials"]
    view = load(root / f"target-view-{revision}.json")["runtime"]
    assert view["root_instance_id"] == ticket["target_root"]
    (analyst,) = [row for row in view["steps"] if row["step"] == "requirements"]
    sid = analyst["session_id"]
    delivered = api.call("query.session", **target, id=sid, limit=100)
    assert delivered["session"]["agent"] == analyst["agent_revision_id"]
    # Do not retain the raw conversation. Each actual user event is checked
    # for leaked private material IDs and digests, plus a positive input control.
    prompts = []
    for event in delivered["events"]:
        if event["kind"] != "user":
            continue
        text = event["content"]
        assert event["session_id"] == sid
        assert all(r["id"] not in text and r["sha256"] not in text for r in records)
        prompts.append(
            {
                "turn": event["turn_id"],
                "sha256": hashlib.sha256(text.encode()).hexdigest(),
                "public": [p["sha256"] for p in public if p["sha256"] in text],
            }
        )
    assert public and any(len(p["public"]) == len(public) for p in prompts)
    write(
        root / f"holdout-boundary-{revision}.json",
        {
            "source": source,
            "target": target,
            "output": output,
            "fingerprint": sealed["receipt"]["fingerprint"],
            "checks": records,
            "analyst": {
                "session": sid,
                "execution": analyst["id"],
                "checked_prompts": prompts,
            },
        },
    )
    print("Verified material boundaries", revision, len(records))


def check_file(blob, ref, folder, expected, plan, day):
    assert hashlib.sha256(blob).hexdigest() == ref["sha256"]
    result = verify(
        {
            "plan": plan,
            "day": day,
            "materials": [
                material(n, (folder / n).read_bytes())
                for n in ("工程量.xlsx", "人工.xlsx")
            ],
            "output": material("download.xlsx", blob),
        }
    )
    assert result["verified"] and result["sha256"] == ref["sha256"]
    diff = compare_expected(material(expected, (folder / expected).read_bytes()), blob)
    assert diff["verified"] and diff["actual_sha256"] == result["sha256"]
    return {"audit": result, "comparison": diff}


def verify_candidate(root, client, case, release, item, tickets):
    old, latest = [t["value"] for t in tickets]
    assert old["status"] == "cancelled" and not old.get("accepted")
    assert latest["status"] == "accepted" and latest["request"]["revision"] == 2
    assert len({old["target_root"], latest["target_root"]}) == 2
    for key in ("output_id", "confirmation_id", "digest"):
        assert old["source_basis"][key] != latest["source_basis"][key]
    for key in ("request_key", "entry", "destination"):
        assert old["request"][key] == latest["request"][key]
    proof = load(root / "engineering-proof.json")
    data = item["data"]
    digest = data["archive_sha256"]
    assert proof["report_digest"] == latest["report_digest"]
    assert latest["report"]["package"]["archive_sha256"] == digest
    assert proof["package"]["archive_sha256"] == digest
    (candidate,) = [
        r["value"]
        for r in release["builds"]
        if r["value"]["archive"]["sha256"] == digest
    ]
    assert candidate["signature"] == "trusted"
    assert candidate["implementation"]["route"] == "delegated"
    assert candidate["implementation"]["delegation_id"] == latest["id"]
    assert candidate["manifest"]["handoff"]["archive_sha256"] == digest
    assert candidate["plan"] == load(root / "samples/public/final.json")
    assert release["holdout"]["state"] == "passed"
    assert release["holdout"]["archive_sha256"] == digest
    assert candidate["trial"]["trial"]["audit"]["verified"]
    checked = {}
    for name, ref, expected, day in [
        ("public", candidate["sample"], "新版日报.xlsx", case["data"]["day"]),
        ("holdout-2", release["holdout"]["sample"], "预期日报.xlsx", "2026-12-16"),
    ]:
        raw = client.post("/materials/content", {**case["scope"], "reference": ref})
        folder = root / "samples" / name
        checked[name] = check_file(raw, ref, folder, expected, candidate["plan"], day)
        assert (
            checked[name]["audit"]["plan_digest"]
            == candidate["manifest"]["plan_digest"]
        )
        (folder / "verified-download.xlsx").write_bytes(raw)
    if item["kind"] == "acceptance":
        assert (
            data["passed"]
            and data["checks"]
            and data["sample_sha256"] == candidate["sample"]["sha256"]
        )
        prefix, cases = "pre-h2-", ["duplicate", "peak"]
    else:
        assert item["kind"] == "release"
        assert (
            data["domain"] == "construction-daily"
            and data["title"] == case["data"]["title"]
        )
        assert data["baseline"] == {
            "pilot": None,
            "projects": [],
            "active": None,
            "impacts": [],
        }
        assert all(
            candidate[k] == data[k]
            for k in ("domain", "title", "review_digest", "baseline")
        )
        assert (
            data["requirements_confirmation"] == candidate["requirements"]
            and data["open"] == []
        )
        prefix, cases = "pre-h3-", ["over-peak"]
    folder = root / "host" / (prefix + item["output"])
    probe = load(folder / "verified.json")
    assert probe["output"] == item["output"] and probe["archive"] == digest
    assert [x["case"] for x in probe["cases"]] == cases
    if item["kind"] == "acceptance":
        from settlement_cases import audit_batches

        audit_batches(folder / "settlement", digest, probe["batch_cases"])
    for test in probe["cases"]:
        directory = folder / test["case"]
        ref = test["receipt"]["reference"]
        intake.check_excel(
            (directory / "rendered.xlsx").read_bytes(), ref["sha256"], directory
        )
    return {
        "verified": checked,
        "candidate": digest,
        "web": probe,
        "ticket": latest["id"],
    }


def browser(root, client, case, view, release, action, examples):
    (job,) = [j["value"] for j in release["items"]]
    assert len(set(job["approvals"])) == 3
    assert job["installed_digest"] == job["candidate"]["archive"]["sha256"]
    assert (
        job["installed_digest"]
        == load(root / "engineering-proof.json")["package"]["archive_sha256"]
    )
    assert all(
        list(root.glob(g + "-*.json"))
        for g in ("requirements", "acceptance", "release")
    )
    pid = load(root / "host/ready.json")["pid"]
    if action == "pilot":
        assert job["state"] == "awaiting_first"
    else:
        assert job["state"] == "handed_over"
        assert view["runtime"]["status"] == "completed"
        assert job["first"] == load(root / "pilot.json")["first"]
    if action == "recover":
        assert load(root / "next.json")["pid"] != pid
        assert not (root / "recover.json").exists()
    group = "next" if action == "next" else "pilot"
    folder = root / "samples" / group
    day = examples[group][0]
    assert day != case["data"]["day"]
    before = time.monotonic()
    mode = {"pilot": "reject", "next": "repeat", "recover": "recover"}[action]
    subprocess.run(
        [
            "node",
            ROOT / "tests/entrypoints/report_browser.mjs",
            client.origin,
            job["project"],
            folder,
            day,
            mode,
            "settlement",
        ],
        check=True,
        timeout=240,
        env={**os.environ},
    )
    receipt = load(folder / "receipt.json")
    assert len(receipt["starts"]) == {"pilot": 2, "next": 1, "recover": 0}[action]
    raw = (folder / "rendered.xlsx").read_bytes()
    trial = check_file(
        raw,
        receipt["reference"],
        folder,
        "预期日报.xlsx",
        load(root / "samples/public/final.json"),
        day,
    )
    current = client.call("query.workflow_release", **case["scope"], root=case["root"])
    (item,) = current["items"]
    first = item["value"]["first"]
    assert first["sha256"] == (
        receipt["reference"]["sha256"] if action == "pilot" else job["first"]["sha256"]
    )
    if action == "recover":
        assert receipt["reference"] == load(root / "pilot.json")["receipt"]["reference"]
    write(
        root / (action + ".json"),
        {
            "pid": pid,
            "receipt": receipt,
            "first": first,
            "proof": trial,
            "elapsed_seconds": time.monotonic() - before,
        },
    )
    print("Verified", day, action, receipt["reference"]["sha256"])
