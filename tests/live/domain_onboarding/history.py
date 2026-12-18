"""Trace changes from an exact published workbook, with or without a live Agent.

The synthetic scenario is created by upgrade.py in an empty directory. The
continuation entry point only accepts a handed-over local P5 intake. Only
submit-rule starts an intake. No operation signs a decision.
"""

import argparse
import base64
import json
import os
import re
import subprocess
import sys
from pathlib import Path
from uuid import uuid4

from upgrade import ROOT, load, sha, write

NAMES = ("工程量.xlsx", "人工.xlsx")
RULE = "按原工区分别汇总后计算工效，改为保留三位小数，其他口径不变。"


def read(path):
    return json.loads(path.read_text())


def private_case(folder):
    if (
        folder
        in {
            ROOT / "target/domain-onboarding" / name
            for name in ("intake-live", "intake-retest", "intake-web-p5")
        }
        and (folder / "publisher.ed25519.pem").is_file()
    ):
        return
    for base in [ROOT / "review", ROOT / "target/domain-onboarding"]:
        if folder.is_relative_to(base) and folder != base:
            name = folder.relative_to(base).parts[0]
            if re.fullmatch(r"p5-[0-9]{8}-[0-9]{4}|p5-j1-[a-z0-9-]+", name):
                return
    raise ValueError("Only a dedicated private P5 intake may continue a handover")


def upload(c, scope, folder, purpose, name):
    file = folder / name
    return c.upload(
        scope,
        {
            "name": name,
            "sha256": sha(file),
            "content_base64": base64.b64encode(file.read_bytes()).decode(),
        },
        purpose,
    )


def entity(c, scope, identity):
    return c.call(
        "query.domain.entity",
        project_id=scope["project_id"],
        epoch=scope["domain_epoch"],
        entity_id=identity,
    )


def current_scope(c, job):
    active = c.call("query.domain.active", domain_id=job["candidate"]["domain"])
    return {"project_id": job["project"], "domain_epoch": active["epoch"]}


def workbook(c, job, identity):
    scope = current_scope(c, job)
    row = entity(c, scope, identity)
    data = row["data"]
    assert (
        data["verified"]
        and data["plan_digest"] == job["candidate"]["manifest"]["plan_digest"]
    )
    assert (
        data["output"]["sha256"] == data["sha256"]
        and data["output"]["project_id"] == job["project"]
    )
    value = c.post("/materials/content", {**scope, "reference": data["output"]})
    from report_materials import digest

    assert digest(value) == data["sha256"]
    return row


def correct(c, token, job, folder, book=None):
    from report_materials import material
    from verify import compare_expected

    scope = current_scope(c, job)
    old = workbook(c, job, book or job["first"]["entity"])
    first = old["data"]
    batch = entity(c, scope, old["origin"]["owner_id"])
    day = batch["data"]["day"]
    revision = batch["data"]["revision"]
    assert day == job["first"]["audit"]["day"]
    write(
        folder / "correction.json",
        {
            "domain": job["candidate"]["domain"],
            "project": job["project"],
            "day": day,
            "revision": revision,
            "sha256": first["sha256"],
            "owner": batch["id"],
        },
    )
    subprocess.run(
        ["node", Path(__file__).with_name("history_correction.mjs"), c.origin, folder],
        check=True,
        timeout=175,
        env={
            "PATH": os.environ["PATH"],
            "HOME": str(Path.home()),
            "DEVDESK_VERIFY_ACCESS_TOKEN": token,
        },
    )
    (start,) = read(folder / "starts.json")
    assert (
        sha(folder / "previous.xlsx")
        == first["sha256"]
        != sha(folder / "rendered.xlsx")
    )
    expected = material("expected.xlsx", (folder / "预期日报.xlsx").read_bytes())
    assert compare_expected(expected, (folder / "rendered.xlsx").read_bytes())[
        "verified"
    ]
    root = start["response"]["execution_id"]
    assert root != old["origin"]["root_id"]
    reports = c.call(
        "query.domain.entities",
        project_id=job["project"],
        epoch=scope["domain_epoch"],
        types=[old["type_ref"]],
    )["records"]
    (new,) = [r for r in reports if r["origin"]["root_id"] == root]
    owner = entity(c, scope, new["origin"]["owner_id"])
    assert new["data"]["sha256"] == sha(folder / "rendered.xlsx")
    assert owner["data"]["day"] == day and owner["data"]["revision"] == revision + 1
    assert [m["sha256"] for m in owner["data"]["materials"][:2]] == [
        sha(folder / n) for n in NAMES
    ]
    assert workbook(c, job, old["id"]) == old
    stored = workbook(c, job, new["id"])
    write(folder / "original-record.json", old)
    write(folder / "revised-list-record.json", new)
    write(folder / "revised-record.json", stored)
    # The list query may add current control state. Compare persisted fields
    # now, then re-read the same individual entity after the release.
    for field in ("id", "type_ref", "revision", "project_id", "origin", "data"):
        assert new[field] == stored[field], field
    result = {
        "original": old["id"],
        "revised": new["id"],
        "from": batch["id"],
        "to": owner["id"],
        "root": root,
        "sha256": new["data"]["sha256"],
    }
    write(folder / "verified.json", result)
    print("PASS corrected and retrieved both workbook records", result, flush=True)
    return stored


def feedback(c, source, job, book, category, description, out, *, browser_token=None):
    out.mkdir(mode=0o700)
    scope = current_scope(c, job)
    row = workbook(c, job, book)
    cmd = {
        **scope,
        "category": category,
        "description": description,
        "command_id": str(uuid4()),
        "workbook_id": book,
        "sha256": row["data"]["sha256"],
    }
    if browser_token:
        owner = entity(c, scope, row["origin"]["owner_id"])
        write(
            out / "feedback.json",
            {
                **{k: v for k, v in cmd.items() if k != "command_id"},
                "intake": source["project_id"],
                "domain": job["candidate"]["domain"],
                "day": owner["data"]["day"],
                "revision": owner["data"]["revision"],
                "execution": row["origin"]["root_id"],
            },
        )
        subprocess.run(
            ["node", Path(__file__).with_name("history_feedback.mjs"), c.origin, out],
            check=True,
            timeout=180,
            env={
                "PATH": os.environ["PATH"],
                "HOME": str(Path.home()),
                "DEVDESK_VERIFY_ACCESS_TOKEN": browser_token,
            },
        )
        submitted = read(out / "command.json")
        assert all(submitted[k] == v for k, v in cmd.items() if k != "command_id")
        cmd = submitted
        response = read(out / "web-response.json")
    else:
        write(out / "command.json", cmd)
        response = c.call("workflow.release.feedback", **cmd)
    assert response == c.call("workflow.release.feedback", **cmd)
    assert (
        response["category"] == category
        and response["source_project"] == source["project_id"]
    )
    write(out / "response.json", response)
    if category == "method":
        assert response["state"] == "discussion"
        view = c.call("query.session", **source, id=response["session_id"])
        (turn,) = [t for t in view["turns"] if t["id"] == response["turn_id"]]
        assert all(
            text in turn["input"]
            for text in [
                row["id"],
                job["root"],
                description,
                job["release_id"],
                cmd["sha256"],
            ]
        )
        write(
            out / "bound-turn.json",
            {
                "agent": view["session"]["runtime_binding"]["agent_configuration"][
                    "agent_revision_id"
                ],
                "turn": turn["id"],
                "status": turn["status"],
            },
        )
        return response
    assert response["state"] == "draft"
    draft = entity(c, source, response["matter"])
    previous = json.loads(draft["data"]["previous"])
    assert not draft["data"]["materials"] and not draft["data"]["references"]
    assert description in draft["data"]["request"]
    for key, expected in {
        "release_id": job["release_id"],
        "root": job["root"],
        "project": job["project"],
        "workbook": book,
        "category": category,
        "execution": row["origin"]["root_id"],
        "batch": row["origin"]["owner_id"],
        "sha256": cmd["sha256"],
        "archive_sha256": job["installed_digest"],
    }.items():
        assert previous[key] == expected, key
    write(out / "draft.json", draft)
    print("PASS linked", category, draft["id"], "to workbook", book, flush=True)
    return draft


def example(folder, day, scale):
    from openpyxl import load_workbook
    from report_samples import generator

    # Separate fixed answers for the same two business rules. The candidate
    # workbook and the platform preview are never used to derive expected data.
    folder.mkdir()
    generator.workbook(
        folder / NAMES[0],
        "工程量",
        [generator.QUANTITY, ["一", "A", 7, day, "m3"], ["一", "B", 10, day, "m3"]],
    )
    generator.workbook(
        folder / NAMES[1],
        "人工",
        [generator.HOURS, ["一", "B", 16, day], ["一", "A", 3, day]],
    )
    left, right = (2.33, 0.63) if scale == 2 else (2.333, 0.625)
    expected = folder / "预期日报.xlsx"
    generator.workbook(
        expected,
        "日报",
        [[day], generator.COLUMNS, ["一", "A", 7, 3, left], ["一", "B", 10, 16, right]],
        header=2,
    )
    if scale == 3:
        book = load_workbook(expected)
        for row in [3, 4]:
            book.active.cell(row, 5).number_format = "0.000"
        book.save(expected)
    return folder


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--sdk",
        type=Path,
        required=True,
        help="Extracted SDK matching the active fixture",
    )
    parser.add_argument(
        "--case",
        type=Path,
        required=True,
        help="Private P5 intake directory with ready.json, case.json and verified.json",
    )
    parser.add_argument("--out", type=Path, required=True, help="New output directory")
    parser.add_argument(
        "--action",
        choices=[
            "snapshot",
            "correct",
            "rule",
            "defect",
            "method",
            "second-project",
            "method-review",
            "submit-rule",
        ],
        default="snapshot",
    )
    parser.add_argument(
        "--release", help="Exact handed-over release_id, required for writes"
    )
    parser.add_argument(
        "--workbook", help="Exact source workbook entity for a feedback item"
    )
    parser.add_argument("--description")
    parser.add_argument(
        "--draft",
        type=Path,
        help="Exact rule feedback directory to submit to the analyst",
    )
    parser.add_argument(
        "--discussion",
        type=Path,
        help="Prior method feedback folder for a read-only review",
    )
    parser.add_argument(
        "--via-web",
        action="store_true",
        help="Submit feedback from the exact historical report in Chromium",
    )
    parser.add_argument(
        "--samples",
        type=Path,
        help="Two synthetic input workbooks and their independent expected result",
    )
    args = parser.parse_args()
    out = args.out.resolve()
    folder = args.case.resolve()
    private_case(folder)
    assert folder.stat().st_mode & 0o077 == 0 and not out.exists()
    case = read(folder / "case.json")
    verified = read(folder / "verified.json")
    assert case["root"] == verified["root"]
    scope = case["scope"]
    url = read(folder / "ready.json")["url"]
    assert re.fullmatch(r"http://127\.0\.0\.1:[1-9]\d*", url)
    sys.path.insert(0, str(ROOT / "tests/support"))
    load(args.sdk.resolve())
    from host_session import access_payload
    from trial import Client
    from upgrade_smoke import selection

    token = access_payload(url)["access_token"]
    c = Client(url, token, timeout=240)
    assert c.call("query.workspace")["data_root"] == str(folder / "data/core")
    state = c.call("query.workflow_release", **scope, root=case["root"])
    (record,) = state["items"]
    job = record["value"]
    assert job["state"] == "handed_over" and job["root"] == case["root"]
    assert job["first"]["sha256"] == verified["first"]["sha256"]
    assert job["installed_digest"] == verified["archive"]
    assert job["approvals"] == verified["approvals"]
    assert len(set(job["approvals"])) == 3
    assert verified["repeat"] == read(folder / "repeat" / "verified.json")
    assert verified["repeat"]["release"] == job["release_id"]
    target = current_scope(c, job)
    assert target["project_id"] != scope["project_id"]
    if args.action == "method-review":
        from history_observe import discussion

        assert args.discussion
        return discussion(c, scope, job, verified, args.discussion.resolve(), out)
    if args.action == "snapshot":
        from history_observe import repeat

        out.mkdir(mode=0o700)
        book = workbook(c, job, job["first"]["entity"])
        assert book["data"]["sha256"] == job["first"]["sha256"]
        execution = c.call(
            "query.domain.workflow",
            project_id=job["project"],
            epoch=target["domain_epoch"],
            execution_id=job["first"]["root"],
        )["runtime"]
        assert (
            execution["status"] == "completed"
            and execution["owner_id"] == book["origin"]["owner_id"]
        )
        write(
            out / "snapshot.json",
            {
                "project": target,
                "package": job["installed_digest"],
                "release_id": job["release_id"],
                "source": scope,
                "root": job["root"],
                "approvals": job["approvals"],
                "workbook": book,
                "repeat": repeat(c, job, target, verified, folder, book),
                "title": c.call("query.workspace", **target)["active_project"]["title"],
                "configuration": selection(c, job["project"], target["domain_epoch"]),
            },
        )
        print("Read-only snapshot", job["release_id"], book["id"])
        return
    assert args.release == job["release_id"], (
        "Writes require --release from this exact snapshot"
    )
    if args.action == "correct":
        assert args.samples
        out.mkdir(mode=0o700)
        for name in (*NAMES, "预期日报.xlsx"):
            (out / name).write_bytes((args.samples / name).read_bytes())
        correct(c, token, job, out, args.workbook)
    elif args.action == "submit-rule":
        from history_observe import submit

        assert args.samples and args.workbook and args.draft
        submit(c, token, scope, job, args, out)
    elif args.action == "second-project":
        out.mkdir(mode=0o700)
        from report_template_upgrade import options

        domain = job["candidate"]["domain"]
        assert (
            c.call("query.domain.active", domain_id=domain)["active"]["digest"]
            == job["installed_digest"]
        )
        command = {
            "epoch": target["domain_epoch"],
            "domain_id": domain,
            "title": "J3 保留原模板与配置",
            "command_id": uuid4().hex,
        }
        write(out / "command.json", command)
        other = c.call("domain.project.create", **command)["id"]
        assert other != job["project"]
        pilot = selection(c, job["project"], target["domain_epoch"])
        minutes = 18 if pilot["data"].get("manager_turn_timeout_minutes") != 18 else 37
        config = options(
            c, other, target["domain_epoch"], job["configuration"], minutes
        )
        assert config["data"]["standard_ref"] == job["configuration"]["standard_ref"]
        write(
            out / "projects.json",
            {
                "pilot": job["project"],
                "retained": other,
                "original": pilot,
                "selection": config,
            },
        )
        print("Added second project", other)
    else:
        assert args.workbook and args.description
        if args.action == "method":
            assert not (folder / "method-feedback.json").exists(), (
                "Check the existing discussion first"
            )
        feedback(
            c,
            scope,
            job,
            args.workbook,
            args.action,
            args.description.strip(),
            out,
            browser_token=token if args.via_web else None,
        )
        if args.action == "method":
            assert read(out / "bound-turn.json")["agent"] in {
                x["agent"] for x in verified["actors"] if x["step"] == "interview"
            }


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions must be enabled")
    main()
