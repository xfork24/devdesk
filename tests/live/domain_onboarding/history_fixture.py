"""Isolated J3 negative and positive controls. Never invoke against a user Host."""

import json
import os
import subprocess
import tempfile
import time
from pathlib import Path
from uuid import uuid4

import release_smoke as probe
from history import NAMES, RULE, correct, example, feedback, upload, workbook
from report_materials import digest, material
from upgrade import sha, write
from verify import compare_expected


def compile_source(folder):
    # The same typed draft contract as the intake package. Only this local
    # fixture supplies deterministic H1 authoring and the changed precision.
    spec = probe.model()
    fields = {
        k: "string" for k in ("day", "title", "request", "previous", "destination")
    }
    fields.update(materials="array", references="array")
    spec["entities"]["case"]["fields"] = fields
    spec["deliveries"]["brief"]["fields"] = fields
    batch = probe.Reports()
    batch.setUp()
    args = spec["workflows"]["exercise"]["steps"][0]["arguments"]
    build = next(
        s for s in spec["workflows"]["exercise"]["steps"] if s["id"] == "build"
    )
    build["arguments"]["title"] = {"input": "request", "pointer": "/title"}
    args["plan"] = {"literal": batch.plan}
    for key in ("previous", "request"):
        args[key] = {"input": "request", "pointer": "/" + key}
        spec["workers"]["requirements"]["fields"][key] = "string"

    def controlled_author(package):
        worker = package / "runtime/worker.mjs"
        original = worker.read_text()
        change = """({previous, request, ...data}) => {
          if (previous) {
            if (JSON.parse(previous).category !== "rule" || !request.includes("三位小数"))
              throw new Error("Unexpected fixture request");
            data.plan = {...data.plan,domain:{...data.plan.domain,revision:2,version:"2.0.0"},compute:{...data.plan.compute,scale:3}};
          }
          return data;
        }"""
        assert original.count("input => input") == 1
        worker.write_text(original.replace("input => input", change))

    return probe.compile_fixture(
        folder, True, source_model=spec, prepare_ui=controlled_author
    )


def uploaded(c, scope, folder, private=False):
    return [
        upload(c, scope, folder, "holdout:input" if private else "input", n)
        for n in NAMES
    ]


def issue(c, scope, out, label, draft=None, omit=False, *, wrong_target=False):
    folder = out / label
    folder.mkdir()
    version = 2 if draft else 1
    day = "2026-12-16" if draft else "2026-12-14"
    sample = example(folder / "public", day, version + 1)
    hidden = example(
        folder / "hidden",
        "2026-12-21" if omit else "2026-12-22" if draft else "2026-12-15",
        version + 1,
    )
    data = (
        draft["data"]
        if draft
        else {
            "previous": "",
            "title": "Synthetic pilot",
            "request": "汇总后两位小数",
            "references": [],
            "destination": "",
        }
    )
    owner = {
        "entity_id": draft["id"] if draft else str(uuid4()),
        "epoch": scope["domain_epoch"],
        "project_id": scope["project_id"],
    }
    case = c.call(
        "domain.entity.put",
        **owner,
        type_ref=probe.DOMAIN + ".case:1",
        expected_revision=draft["revision"] if draft else 0,
        command_id=uuid4().hex,
        data={**data, "day": day, "materials": uploaded(c, scope, sample)},
    )
    root = c.call(
        "domain.workflow.start",
        **owner,
        expected_revision=case["revision"],
        command_id=uuid4().hex,
    )["execution_id"]
    write(folder / "input.json", {"root": root, "matter": case})
    commands = []
    for name in probe.GATES:
        if wrong_target and name == "acceptance":
            try:
                probe.wait_signoff(c, scope, root, name)
            except AssertionError as rejected:
                assert "关联修订与原交接目标不符" in str(rejected), rejected
                state = c.call("query.workflow_release", **scope, root=root)
                assert not state["items"] and not state["builds"]
                write(
                    folder / "refusal.json",
                    {"root": root, "reason": str(rejected), "state": state},
                )
                print(
                    "PASS changed pilot ID rejected before package preparation",
                    flush=True,
                )
                return
            raise AssertionError("Forged pilot escaped origin checks")
        view, step = probe.wait_signoff(c, scope, root, name)
        state = c.call("query.workflow_release", **scope, root=root)
        decision = next(d for d in state["decisions"] if d["kind"] == name)
        assert (
            not decision["signed"]
            and decision["output"] == step["outputs"]["result"]
            and not state["items"]
        )
        if name == "requirements":
            assert decision["data"]["plan"]["compute"]["scale"] == version + 1
        if name == "acceptance":
            candidate = state["builds"][0]["value"]
            assert candidate["signature"] == "trusted" and decision["data"]["passed"]
            assert candidate["archive"]["sha256"] == decision["data"]["archive_sha256"]
            assert candidate["manifest"]["domain"]["revision"] == version
            assert decision["data"]["sample_sha256"] == candidate["sample"]["sha256"]
            refs = candidate["trial"]["batch_evidence"]
            assert set(refs) == {"corrected", "resubmitted", "wrong_day"}
            recovered = c.call(
                "material.process",
                **scope,
                command_id=uuid4().hex,
                operation="inspect",
                materials=list(refs.values()),
            )
            for index, item in enumerate(recovered["materials"]):
                assert (
                    not item["partial"]
                    and item["sha256"] == list(refs.values())[index]["sha256"]
                )
                receipt = json.loads(item["text"])
                assert (
                    receipt["build_id"] == candidate["build_id"]
                    and receipt["requirements"] == candidate["requirements"]
                )
                assert receipt["archive_sha256"] == candidate["archive"]["sha256"]
            write(folder / "batch-inspect.json", recovered)
            cmd = {
                **scope,
                "command_id": uuid4().hex,
                "root": root,
                "day": "2026-12-21"
                if omit
                else "2026-12-22"
                if draft
                else "2026-12-15",
                "requirements_output": state["holdout"]["requirements_output"],
                "materials": uploaded(c, scope, hidden, True),
                "expected": upload(
                    c, scope, hidden, "holdout:expected", "预期日报.xlsx"
                ),
            }
            assert c.call("workflow.release.holdout", **cmd)["sealed"]
            deadline = time.monotonic() + 165
            while time.monotonic() < deadline:
                gate = c.call("query.workflow_release", **scope, root=root)["holdout"]
                if gate["state"] in ("passed", "failed"):
                    break
                time.sleep(0.5)
            assert (
                gate["state"] == "passed"
                and gate["archive_sha256"] == candidate["archive"]["sha256"]
            ), gate
            for group, ref in [(sample, candidate["sample"]), (hidden, gate["sample"])]:
                content = c.post("/materials/content", {**scope, "reference": ref})
                (group / "rendered.xlsx").write_bytes(content)
                assert digest(content) == ref["sha256"]
                assert compare_expected(
                    material("expected.xlsx", (group / "预期日报.xlsx").read_bytes()),
                    content,
                )["verified"]
            if draft:
                assert draft["data"]["title"].startswith("规则修订 · ")
                assert candidate["title"] == "Synthetic pilot" != draft["data"]["title"]
                assert (
                    candidate["baseline"]["pilot"]
                    == json.loads(draft["data"]["previous"])["project"]
                )
            write(folder / "trial.json", {"candidate": candidate, "holdout": gate})
        cmd = {
            **scope,
            "command_id": uuid4().hex,
            "target": root,
            "expected_revision": view["record"]["revision"],
            "payload": {
                "step": name,
                "execution_id": step["id"],
                "input_digest": step["input_digest"],
                "outputs": step["outputs"],
                "accept_result": True,
                "reason": "Isolated J3 regression, generated files only.",
            },
        }
        if name == "release":
            assert decision["data"]["baseline"] == candidate["baseline"]
            if omit:
                baseline = candidate["baseline"]
                assert len(baseline["projects"]) == 1
                second = c.call(
                    "domain.project.create",
                    domain_id=probe.APP,
                    epoch=baseline["active"]["epoch"],
                    title="Another synthetic project",
                    command_id=uuid4().hex,
                )["id"]
                assert second not in baseline["projects"]
                try:
                    c.call("workflow.step.confirm", **cmd)
                except probe.Invalid as error:
                    assert "项目范围" in str(error), error
                    denied = c.call("query.workflow_release", **scope, root=root)
                    assert not denied["items"] and not next(
                        d["signed"]
                        for d in denied["decisions"]
                        if d["kind"] == "release"
                    )
                    write(
                        folder / "refusal.json",
                        {
                            "root": root,
                            "baseline": baseline,
                            "added": second,
                            "error": error.details,
                            "output": decision["output"],
                        },
                    )
                    print(
                        "PASS second project omitted from H3 prevented signing and release",
                        second,
                        flush=True,
                    )
                    return second
                raise AssertionError("Missing project escaped impact check")
        c.call("workflow.step.confirm", **cmd)
        commands.append(cmd)
        print("Synthetic gate", label, name, decision["output"], flush=True)
    probe.wait_signoff(c, scope, root, None)
    job = probe.wait_job(c, scope, root, "awaiting_first")
    assert len(set(job["approvals"])) == 3
    write(folder / "confirmations.json", commands)
    return job


def deliver(c, token, out, scope, job, day, scale):
    folder = example(out, day, scale)
    subprocess.run(
        [
            "node",
            Path(probe.__file__).with_name("report_browser.mjs"),
            c.origin,
            job["project"],
            folder,
            day,
            "upgrade",
            "receipt",
        ],
        check=True,
        timeout=175,
        env={
            "PATH": os.environ["PATH"],
            "HOME": str(Path.home()),
            "DEVDESK_VERIFY_ACCESS_TOKEN": token,
        },
    )
    result = probe.wait_job(c, scope, job["root"], "handed_over")
    assert result["first"]["sha256"] == sha(folder / "rendered.xlsx")
    assert compare_expected(
        material("expected.xlsx", (folder / "预期日报.xlsx").read_bytes()),
        (folder / "rendered.xlsx").read_bytes(),
    )["verified"]
    write(folder / "handed-over.json", result)
    return result


def run(host, web, out):
    with tempfile.TemporaryDirectory(dir=out, prefix="feedback-") as tmp:
        folder = Path(tmp)
        archive = compile_source(folder)
        with probe.create_host(folder, host, web) as (client, token):
            scope = probe.exercise(client, folder, archive, configure_only=True)
            first = issue(client, scope, out, "initial")
            published = deliver(
                client, token, out / "pilot", scope, first, "2026-12-16", 2
            )
            # Deliberate, hand-checked correction of 7 to 8, preserving the second group.
            from openpyxl import load_workbook

            correction = example(out / "correction", "2026-12-16", 2)
            for name, cell, value in [
                (NAMES[0], "C2", 8),
                ("预期日报.xlsx", "C3", 8),
                ("预期日报.xlsx", "E3", 2.67),
            ]:
                book = load_workbook(correction / name)
                book.active[cell] = value
                book.save(correction / name)
            revised = correct(client, token, published, correction)
            report = revised["id"]
            defect = feedback(
                client,
                scope,
                published,
                report,
                "defect",
                "合成联调，请检查工效显示位数。",
                out / "defect",
                browser_token=token,
            )
            try:
                feedback(
                    client,
                    scope,
                    published,
                    report,
                    "method",
                    "如何更早确认取整规则？",
                    out / "method",
                )
            except probe.Invalid as error:
                assert "没有可联系的分析师" in str(error)
                write(out / "method" / "blocked.json", error.details)
            else:
                raise AssertionError("No Analyst exists in the Worker fixture")
            stale = feedback(
                client, scope, published, report, "rule", RULE, out / "rule"
            )
            other = issue(client, scope, out, "omitted", stale, omit=True)
            forged = feedback(
                client,
                scope,
                published,
                report,
                "rule",
                RULE,
                out / "misdirected",
            )
            link = json.loads(forged["data"]["previous"])
            link["project"] = other
            forged["data"].update(
                previous=json.dumps(link), title="Another synthetic project"
            )
            issue(client, scope, out, "tampered", forged, wrong_target=True)
            latest = feedback(
                client,
                scope,
                published,
                report,
                "rule",
                RULE + "请同时列明新建项目。",
                out / "renewed",
                browser_token=token,
            )
            update = issue(client, scope, out, "accepted", latest)
            assert set(update["candidate"]["baseline"]["projects"]) == {
                other,
                published["project"],
            }
            assert update["project"] == published["project"]
            assert not set(update["approvals"]) & set(published["approvals"])
            assert (
                update["candidate"]["manifest"]["previous"]["archive_sha256"]
                == published["installed_digest"]
            )
            successor = deliver(
                client, token, out / "revised-pilot", scope, update, "2026-12-20", 3
            )
            for label, identity in [
                ("revised", report),
                ("original", published["first"]["entity"]),
            ]:
                retained = workbook(client, published, identity)
                write(out / "revised-pilot" / (label + "-record.json"), retained)
                assert retained == json.loads(
                    (correction / (label + "-record.json")).read_text()
                )
            write(
                out / "evidence.json",
                {
                    "first": published["release_id"],
                    "next": successor["release_id"],
                    "source": scope,
                    "previous": json.loads(latest["data"]["previous"]),
                    "rule_draft": latest["id"],
                    "defect_draft": defect["id"],
                    "missing_project": other,
                    "pilot": published["project"],
                    "approvals": [published["approvals"], successor["approvals"]],
                    "method": "no analyst in fixture",
                    "limits": ["no paid Agent", "defect recorded only"],
                },
            )
            print(
                "PASS corrected, linked rule revision, revised package delivered, both originals retrieved",
                flush=True,
            )
