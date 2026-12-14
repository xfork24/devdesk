"""Synthetic multi-project template upgrades, exact pilot approvals and rollback.

Run with a disposable local Host. The only input files come from public synthetic
fixtures. Every output is downloaded via its real packaged page and compared to
an independently prepared expected workbook.
"""

import argparse
import io
import json
import os
import subprocess
import tempfile
from pathlib import Path
from uuid import uuid4

from openpyxl import Workbook, load_workbook
from openpyxl.styles import PatternFill
from release_smoke import (
    APP,
    ROOT,
    Reports,
    compile_fixture,
    create_host,
    digest,
    exercise,
    generator,
    publish,
    wait_job,
)
from report_materials import material
from upgrade_smoke import blocked, selection
from verify import compare_expected, verify

LABELS = {1: "甲区明细表", 2: "乙区汇总表", 3: "乙区汇总表"}


def template(revision):
    book = Workbook()
    sheet = book.active
    sheet.title = "日报"
    sheet["B1"] = LABELS[revision]
    sheet.merge_cells("B1:D1" if revision == 1 else "B1:E1")
    sheet.freeze_panes = "A3" if revision == 1 else "B3"
    sheet.print_area = "A1:E12" if revision == 1 else "A1:E16"
    for i, value in enumerate(generator.COLUMNS, 1):
        cell = sheet.cell(2, i, value)
        cell.fill = PatternFill(
            "solid", fgColor="345765" if revision == 1 else "902021"
        )
        sheet.column_dimensions[cell.column_letter].width = 24 if revision == 1 else 18
    book.create_sheet("口径")["A1"] = LABELS[revision]
    raw = io.BytesIO()
    book.save(raw)
    return raw.getvalue()


def batch_for(version, templates):
    batch = Reports()
    batch.setUp()
    batch.plan["compute"]["scale"] = 3 if version == 3 else 2
    batch.plan["domain"].update(revision=version, version=f"{version}.0.0")
    file = material("模板.xlsx", templates[version])
    batch.plan["output"].update(template_sha256=file["sha256"], capacity=8)
    batch.request["materials"].append(file)
    return batch


def example(folder, version, day, templates):
    """Generate inputs and an answer without consulting a candidate or renderer."""
    _, left, right, rows, _ = generator.CASES["holdout"]
    generator.workbook(
        folder / "工程量.xlsx",
        "工程量",
        [generator.QUANTITY] + [[*row, day, "m3"] for row in left],
    )
    generator.workbook(
        folder / "人工.xlsx", "人工", [generator.HOURS] + [[*row, day] for row in right]
    )
    (folder / "模板.xlsx").write_bytes(templates[version])
    (folder / "异版.xlsx").write_bytes(templates[2 if version == 1 else 1])
    book = load_workbook(io.BytesIO(templates[version]))
    sheet = book["日报"]
    sheet["A1"] = day
    for i, row in enumerate(rows, 3):
        for j, value in enumerate(row, 1):
            sheet.cell(i, j, value)
        if version == 3:
            sheet.cell(i, 5).value = [2.333, 0.625, 1.286][i - 3]
        sheet.cell(i, 5).number_format = "0.000" if version == 3 else "0.00"
    book.save(folder / "预期日报.xlsx")


def prepared(folder, version, day, templates):
    def file(name):
        return material(name, (folder / name).read_bytes())

    return {
        "day": day,
        "plan": batch_for(version, templates).plan,
        "materials": [file(name) for name in ("工程量.xlsx", "人工.xlsx", "模板.xlsx")],
        "expected": file("预期日报.xlsx"),
    }


def order(client, token, project, epoch, output, templates, version, day, tag):
    folder = output / tag
    example(folder, version, day, templates)
    contract = prepared(folder, version, day, templates)
    before = selection(client, project, epoch)["data"]
    assert before["standard_ref"] == f"{APP}.standard:{version}"
    assert before["workflow_ref"] == f"{APP}.generate:{version}"
    subprocess.run(
        [
            "node",
            Path(__file__).with_name("report_browser.mjs").resolve(),
            client.origin,
            project,
            folder,
            day,
            "template",
            "receipt",
        ],
        check=True,
        env={**os.environ, "DEVDESK_VERIFY_ACCESS_TOKEN": token},
        timeout=155,
    )
    receipt = json.loads((folder / "receipt.json").read_text())
    assert len(receipt["starts"]) == 1
    assert receipt["project_id"] == receipt["reference"]["project_id"] == project
    blob = (folder / "rendered.xlsx").read_bytes()
    assert digest(blob) == receipt["reference"]["sha256"]
    comparison = compare_expected(contract["expected"], blob)
    audit = verify({**contract, "output": material("rendered.xlsx", blob)})
    assert comparison["verified"] and audit["verified"]
    assert audit["inputs"][2] == digest(templates[version])
    rows = client.call(
        "query.domain.entities",
        project_id=project,
        epoch=epoch,
        types=[f"{APP}.workbook:{version}"],
    )["records"]
    row = next(r for r in rows if r["data"]["output"] == receipt["reference"])
    workflow = client.call(
        "query.domain.workflow",
        project_id=project,
        epoch=epoch,
        execution_id=row["origin"]["root_id"],
    )
    run = workflow["record"]["data"]
    assert (
        run["status"] == "completed" and run["workflow_ref"] == before["workflow_ref"]
    )
    assert run["plan"]["standard_ref"] == before["standard_ref"]
    owner = client.call(
        "query.domain.entity",
        project_id=project,
        epoch=epoch,
        entity_id=row["origin"]["owner_id"],
    )
    refs = owner["data"]["materials"]
    assert len(refs) == 3 and all(f["project_id"] == project for f in refs)
    assert [f["sha256"] for f in refs] == audit["inputs"]
    assert (
        refs[2]["purpose"] == "template"
        and row["data"]["plan_digest"] == audit["plan_digest"]
    )
    result = {
        "tag": tag,
        "project": project,
        "day": day,
        "revision": version,
        "epoch": epoch,
        "root": row["origin"]["root_id"],
        "workflow_ref": run["workflow_ref"],
        "standard_ref": run["plan"]["standard_ref"],
        "template": LABELS[version],
        "reference": receipt["reference"],
        "comparison": comparison,
        "audit": audit,
    }
    generator.put(folder / "verified.json", result)
    print(
        "PASS",
        tag,
        day,
        project,
        LABELS[version],
        run["workflow_ref"],
        audit["sha256"],
        flush=True,
    )
    return result


def history(client, orders, epoch):
    for order in orders:
        content = client.post(
            "/materials/content",
            {
                "project_id": order["project"],
                "domain_epoch": epoch,
                "reference": order["reference"],
            },
        )
        assert digest(content) == order["audit"]["sha256"]
    print("PASS historical downloads still match", len(orders), "orders", flush=True)


def options(client, project, epoch, base, minutes):
    scope = {"project_id": project, "domain_epoch": epoch}
    current = client.call("query.workspace", **scope)["active_project"]
    client.call(
        "project.configuration.update",
        **scope,
        target=project,
        expected_revision=current["revision"],
        command_id=uuid4().hex,
        payload={**base, "manager_turn_timeout_minutes": minutes},
    )
    return selection(client, project, epoch)


def run(host, web, out, *, during_upgrade=None):
    templates = {1: template(1), 2: template(2)}
    templates[3] = templates[2]
    orders = []
    releases = []

    def issue(client, scope, version):
        batch = batch_for(version, templates)
        _, root, job = publish(client, scope, batch)
        candidate = job["candidate"]
        assert (
            candidate["trial"]["trial"]["input_digests"][-1]
            == candidate["manifest"]["template_sha256"]
            == digest(templates[version])
        )
        assert len(set(job["approvals"])) == 3
        archive = client.post(
            "/materials/content", {**scope, "reference": candidate["archive"]}
        )
        assert digest(archive) == job["installed_digest"]
        (out / f"candidate-{version}.zip").write_bytes(archive)
        generator.put(out / f"manifest-{version}.json", candidate["manifest"])
        if releases:
            previous = candidate["manifest"]["previous"]
            assert previous["archive_sha256"] == releases[-1]["archive_sha256"]
            assert {r["workflow_ref"] for r in previous["retained"]} == {
                f"{APP}.generate:{v}" for v in range(1, version)
            }
        releases.append(
            {
                "root": root,
                "id": job["release_id"],
                "archive_sha256": job["installed_digest"],
                "approvals": job["approvals"],
                "impact": candidate["baseline"],
                "epoch": job["epoch"],
            }
        )
        return root, job

    with tempfile.TemporaryDirectory(dir=out, prefix="isolated-") as tmp:
        folder = Path(tmp)
        archive = compile_fixture(folder)
        with create_host(folder, host, web) as (client, token):
            scope = exercise(client, folder, archive, configure_only=True)
            root, initial = issue(client, scope, 1)
            pilot = initial["project"]
            epoch = initial["epoch"]
            orders.append(
                order(
                    client,
                    token,
                    pilot,
                    epoch,
                    out,
                    templates,
                    1,
                    "2026-12-16",
                    "initial",
                )
            )
            original = wait_job(client, scope, root, "handed_over")
            assert original["first"]["sha256"] == orders[-1]["audit"]["sha256"]
            options(client, pilot, epoch, original["configuration"], 37)
            other = client.call(
                "domain.project.create",
                domain_id=APP,
                epoch=epoch,
                title="Preserved template A",
                command_id=uuid4().hex,
            )["id"]
            stable = options(client, other, epoch, original["configuration"], 18)
            root, second = issue(client, scope, 2)
            assert second["project"] == pilot
            epoch = second["epoch"]
            orders.append(
                order(
                    client,
                    token,
                    pilot,
                    epoch,
                    out,
                    templates,
                    2,
                    "2026-12-17",
                    "pilot-B",
                )
            )
            assert (
                wait_job(client, scope, root, "handed_over")["first"]["sha256"]
                == orders[-1]["audit"]["sha256"]
            )
            orders.append(
                order(
                    client,
                    token,
                    other,
                    epoch,
                    out,
                    templates,
                    1,
                    "2026-12-17",
                    "other-A",
                )
            )
            assert selection(client, other, epoch) == stable
            selected = selection(client, pilot, epoch)["data"]
            assert selected["manager_turn_timeout_minutes"] == 37

            resume = None

            def drift(candidate):
                nonlocal resume
                assert set(candidate["baseline"]["projects"]) == {pilot, other}
                assert candidate["baseline"]["pilot"] == pilot
                if during_upgrade:
                    resume = during_upgrade(client, candidate, epoch, out, templates)
                else:
                    options(client, other, epoch, original["configuration"], 23)

            _, stale, refused = publish(
                client, scope, batch_for(3, templates), before_release=drift
            )
            assert "项目范围" in refused["error"]["message"]
            assert (
                not refused["decision"]["signed"]
                and not client.call("query.workflow_release", **scope, root=stale)[
                    "items"
                ]
            )
            generator.put(
                out / "stale.json",
                {
                    "root": stale,
                    "error": refused["error"],
                    "output": refused["decision"]["output"],
                },
            )
            print("PASS stale release approval blocked", flush=True)
            if resume:
                orders.append(resume())
            stable = selection(client, other, epoch)
            root, third = issue(client, scope, 3)
            assert set(third["candidate"]["baseline"]["projects"]) == {pilot, other}
            assert third["project"] == pilot and third["epoch"] > epoch
            epoch = third["epoch"]

        with create_host(folder, host, web) as (client, token):
            assert wait_job(client, scope, root, "awaiting_first") == third
            blocked(
                lambda: client.call(
                    "domain.project.create",
                    domain_id=APP,
                    epoch=epoch,
                    title="Blocked",
                    command_id=uuid4().hex,
                )
            )
            history(client, orders, epoch)
            orders.append(
                order(
                    client,
                    token,
                    pilot,
                    epoch,
                    out,
                    templates,
                    3,
                    "2026-12-18",
                    "revised-B",
                )
            )
            accepted = wait_job(client, scope, root, "handed_over")
            assert accepted["first"]["sha256"] == orders[-1]["audit"]["sha256"]
            orders.append(
                order(
                    client,
                    token,
                    other,
                    epoch,
                    out,
                    templates,
                    1,
                    "2026-12-18",
                    "retained-A",
                )
            )
            assert selection(client, other, epoch) == stable
            record = client.call("query.workflow_release", **scope, root=root)["items"][
                0
            ]
            client.call(
                "workflow.release.reconcile",
                **scope,
                command_id=uuid4().hex,
                expected_revision=record["revision"],
                release_id=third["release_id"],
                action="rollback",
                reason="Restore the synthetic dual-template package",
                archive_sha256=third["installed_digest"],
                previous_digest=second["installed_digest"],
            )
            rolled = wait_job(client, scope, root, "rolled_back")
            assert rolled["restored"]["active"]["digest"] == second["installed_digest"]
            epoch = rolled["restored"]["active"]["epoch"]
            assert selection(client, pilot, epoch)["data"] == selected
            assert selection(client, other, epoch) == stable
            orders.append(
                order(
                    client,
                    token,
                    pilot,
                    epoch,
                    out,
                    templates,
                    2,
                    "2026-12-19",
                    "restored-B",
                )
            )
            orders.append(
                order(
                    client,
                    token,
                    other,
                    epoch,
                    out,
                    templates,
                    1,
                    "2026-12-19",
                    "restored-A",
                )
            )
            history(client, orders, epoch)
            assert len({row["root"] for row in orders}) == (8 if during_upgrade else 7)
            generator.put(
                out / "evidence.json",
                {
                    "fixture": "disposable synthetic Workers",
                    "orders": orders,
                    "pilot": pilot,
                    "other": other,
                    "releases": releases,
                    "restored": rolled["restored"],
                    "history": rolled["history"],
                    "drift_refused": stale,
                },
            )
            print(
                f"PASS {len(orders)} independently verified downloads, 3 releases, two distinct projects, activation rollback",
                flush=True,
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", required=True, type=Path)
    parser.add_argument("--web", required=True, type=Path)
    args = parser.parse_args()
    target = ROOT / "target/domain-onboarding/upgrade-live"
    target.mkdir(parents=True, exist_ok=True)
    directory = Path(tempfile.mkdtemp(prefix="templates-", dir=target))
    print("Evidence", directory, flush=True)
    run(args.host.resolve(), args.web.resolve(), directory)
