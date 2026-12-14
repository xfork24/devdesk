"""Keep a real pilot batch open between the tested build and H3.

The caller owns a new disposable workspace, checks the exact refusal and
then invokes resume. Both operations use the same user-facing Host API.
"""

import io
import time
from uuid import uuid4

from openpyxl import load_workbook
from report_materials import digest, material
from report_template_upgrade import APP, LABELS, generator, selection, verify
from upgrade import write


def pause(c, candidate, epoch, out, templates):
    baseline = candidate["baseline"]
    project = baseline["pilot"]
    scope = {"project_id": project, "domain_epoch": epoch}
    folder = out / "in-flight"
    day = "2026-12-15"
    version = 2
    assert candidate["manifest"]["domain"]["revision"] == 3
    current = selection(c, project, epoch)
    assert current["data"]["workflow_ref"] == f"{APP}.generate:{version}"
    previous = next(r for r in baseline["impacts"] if r["project"] == project)
    assert not previous["in_flight"] and previous["selection"]["id"] == current["id"]
    generator.workbook(
        folder / "工程量.xlsx",
        "工程量",
        [generator.QUANTITY] + [["一", "A", 3, day, "m3"] for _ in range(500)],
    )
    generator.workbook(
        folder / "人工.xlsx",
        "人工",
        [generator.HOURS] + [["一", "A", 2, day] for _ in range(500)],
    )
    (folder / "模板.xlsx").write_bytes(templates[2])
    files = [
        material(n, (folder / n).read_bytes())
        for n in ("工程量.xlsx", "人工.xlsx", "模板.xlsx")
    ]
    refs = [
        c.upload(scope, f, "template" if i == 2 else "input")
        for i, f in enumerate(files)
    ]
    owner = {"entity_id": str(uuid4()), "epoch": epoch, "project_id": project}
    row = c.call(
        "domain.entity.put",
        **owner,
        command_id=uuid4().hex,
        type_ref=f"{APP}.batch:{version}",
        expected_revision=0,
        data={"day": day, "revision": 1, "materials": refs},
    )
    config = c.call(
        "query.work_configuration", **scope, owner_id=row["id"], view="start"
    )["configuration"]
    start = c.call(
        "domain.workflow.start",
        **owner,
        command_id=uuid4().hex,
        expected_revision=row["revision"],
        work_configuration_ref=config["id"],
    )
    root = start["execution_id"]

    def view():
        return c.call(
            "query.domain.workflow", project_id=project, epoch=epoch, execution_id=root
        )

    def control(method):
        state = view()
        run = state["runtime"]
        assert run["status"] not in ("completed", "failed", "cancelled")
        result = c.call(
            "workflow." + method,
            **scope,
            target=root,
            command_id=uuid4().hex,
            expected_revision=state["record"]["revision"],
            payload={
                "control_version": run["control_version"],
                "plan_revision_id": run["active_plan_revision_id"],
                "reason": "Synthetic in-flight upgrade control",
            },
        )
        assert result["accepted"]
        return view()

    paused = control("pause")
    assert paused["runtime"]["paused"]
    assert paused["runtime"]["plan"]["standard_ref"] == f"{APP}.standard:{version}"
    write(
        folder / "paused.json",
        {"start": start, "impact": baseline, "config": config, "view": paused},
    )
    print("Paused prior package's live batch", root, flush=True)

    def finish():
        during = view()
        assert (
            during["runtime"]["paused"] and during["runtime"]["status"] != "completed"
        )
        assert selection(c, project, epoch) == current
        assert (
            c.call("query.domain.active", domain_id=APP)["active"]["digest"]
            == baseline["active"]["digest"]
        )
        assert (
            c.call("query.workspace", **scope)["active_project"]["revision"]
            == previous["revision"]
        )
        write(folder / "during.json", during)
        resumed = control("resume")
        assert not resumed["runtime"]["paused"]
        limit = time.monotonic() + 65
        while time.monotonic() < limit:
            observed = view()
            run = observed["runtime"]
            if run["status"] in ("completed", "failed", "cancelled", "blocked"):
                break
            time.sleep(0.25)
        write(folder / "completed.json", observed)
        assert run["status"] == "completed"
        for field in (
            "active_plan_revision_id",
            "owner_id",
            "workflow_ref",
            "inputs",
            "plan",
        ):
            assert run[field] == paused["runtime"][field], field
        records = c.call(
            "query.domain.entities",
            project_id=project,
            epoch=epoch,
            types=[f"{APP}.workbook:{version}"],
        )["records"]
        (book,) = [x for x in records if x["origin"]["root_id"] == root]
        reference = book["data"]["output"]
        data = c.post("/materials/content", {**scope, "reference": reference})
        (folder / "rendered.xlsx").write_bytes(data)
        assert digest(data) == reference["sha256"]
        sheet = load_workbook(io.BytesIO(data))["日报"]
        assert [sheet.cell(3, i).value for i in range(1, 6)] == [
            "一",
            "A",
            1500,
            1000,
            1.5,
        ]
        assert (
            sheet["E3"].number_format == "0.00" and sheet["B1"].value == LABELS[version]
        )
        from report_template_upgrade import batch_for

        audit = verify(
            {
                "plan": batch_for(version, templates).plan,
                "day": day,
                "materials": files,
                "output": material("rendered.xlsx", data),
            }
        )
        assert audit["verified"]
        result = {
            "tag": "in-flight",
            "project": project,
            "root": root,
            "day": day,
            "revision": version,
            "epoch": epoch,
            "workflow_ref": run["workflow_ref"],
            "standard_ref": run["plan"]["standard_ref"],
            "reference": reference,
            "audit": audit,
            "source": "host_rpc",
        }
        write(folder / "verified.json", result)
        print(
            "PASS in-flight resumed under frozen Standard, 500 rows per file",
            root,
            flush=True,
        )
        return result

    return finish
