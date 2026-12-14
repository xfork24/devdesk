"""Oracle for the H1-B success, correction and rejection cases, independent of the worker."""

import datetime as dt
import hashlib
import json
import tempfile
from pathlib import Path
from urllib.error import HTTPError

from batch_evidence import run_batches
from intake import check_excel, write
from openpyxl import load_workbook
from report_samples import generator

DAY = "2026-12-14"
NATIVE = dt.date.fromisoformat(DAY)
TIME = dt.datetime.combine(NATIVE, dt.time(23, 59, 59))
MALFORMED = {
    "missing": ("C2", None),
    "formula": ("C2", "=6+6"),
    "negative": ("C2", -1),
    "date": ("D2", "2026-12-15"),
    "unit": ("E2", "cm3"),
    "hidden": None,
    "empty": None,
    "unpaired": ("B2", "未匹配"),
    "zero": None,
    "slash-date": ("D2", "2026/12/14"),
    "timestamp-text": ("D2", "2026-12-14T12:00:00"),
    "zoned-text": ("D2", "2026-12-14T12:00:00+08:00"),
    "native-cross-day": ("D2", TIME + dt.timedelta(seconds=2)),
}


ERRORS = {
    "missing": "为空",
    "formula": "公式",
    "negative": "负值",
    "date": "日期",
    "unit": "单位",
    "hidden": "隐藏",
    "empty": "明细",
    "unpaired": "缺失",
    "zero": "分母为零",
    "slash-date": "日期",
    "timestamp-text": "日期",
    "zoned-text": "日期",
    "native-cross-day": "日期",
    "excluded": "明细",
}
# H1 fixes labour as hours with no unit column. The four-column source
# still needs its own invalid dates, missing, formula, hidden and key cases.
for label in (
    "missing",
    "formula",
    "negative",
    "hidden",
    "date",
    "slash-date",
    "empty",
    "unpaired",
):
    MALFORMED["hours-" + label] = MALFORMED[label]
    ERRORS["hours-" + label] = ERRORS[label]
MALFORMED["excluded"] = None
DATE_VARIANTS = {
    "missing": (DAY, DAY),
    "formula": (NATIVE, DAY),
    "negative": (TIME, DAY),
    "hours-missing": (DAY, DAY),
    "hours-formula": (DAY, NATIVE),
    "hours-negative": (DAY, TIME),
}


def schedule(*, extra_dates=False):
    result = {"correct": None}
    for name in MALFORMED:
        if not extra_dates and name in (
            "timestamp-text",
            "zoned-text",
            "native-cross-day",
        ):
            continue  # SDK-only edge probes, outside the 19 signed browser pairs.
        result[name] = ERRORS[name]
        result["fix-" + name] = None
    return {**result, "revised": None}


def make_samples(directory, *, extra_dates=False):
    # The project and zone keys both distinguish code point from pinyin ordering.
    # Repeated readings test sum-before-rounding and reject a row-wise join.
    for case in schedule(extra_dates=extra_dates):
        updated = case == "revised"
        folder = directory / case
        quantities = [
            ["王区", "王区", 0.6, DAY, "m3"],
            ["王区", "王区", 0.6, DAY, "m3"],
            ["张区", "王区", 7.4, NATIVE, "m3"],
            ["王区", "张区", 8, TIME, "m3"],
            ["张区", "张区", 201, DAY, "m3"],
            ["总计", "张区", 50, DAY, "m3"],
            ["王区", "小计", 20, DAY, "m3"],
            ["小计", "张区", 14, DAY, "m3"],
            ["王区", "总计", 7, DAY, "m3"],
            # U+FF21 sorts before U+20000 by scalar value, after it by UTF-16.
            ["𠀀", "张区", 9, DAY, "m3"],
            ["Ａ", "𠀀", 10, DAY, "m3"],
            ["Ａ", "Ａ", 11, DAY, "m3"],
        ]
        hours = [
            ["王区", "张区", 1.1, TIME],
            ["王区", "张区", 1.9 if updated else 1.1, TIME],
            ["王区", "王区", 2, NATIVE],
            ["张区", "张区", 200, DAY],
            ["张区", "王区", 3, NATIVE],
            ["Ａ", "𠀀", 2.5, DAY],
            ["Ａ", "Ａ", 1, DAY],
            ["𠀀", "张区", 3, DAY],
        ]
        base = case.removeprefix("fix-")
        if base in DATE_VARIANTS:
            left, right = DATE_VARIANTS[base]
            for row in quantities:
                row[3] = left
            for row in hours:
                row[3] = right
        source = hours if case.startswith("hours-") else quantities
        if case == "zero":
            hours[2][2] = 0
        if case in ("empty", "hours-empty"):
            source.clear()
        if case == "excluded":
            quantities = quantities[5:9]
        if change := MALFORMED.get(case):
            cell, value = change
            source[0][ord(cell[0]) - ord("A")] = value
        quantity = folder / "工程量.xlsx"
        generator.workbook(quantity, "工程量", [generator.QUANTITY, *quantities])
        generator.workbook(folder / "人工.xlsx", "人工", [generator.HOURS, *hours])
        if case in ("hidden", "hours-hidden"):
            file = folder / "人工.xlsx" if case == "hours-hidden" else quantity
            book = load_workbook(file)
            book.active.row_dimensions[2].hidden = True
            book.save(file)
        if case not in MALFORMED:
            rows = [
                ["张区", "张区", 201, 200, 1.01],
                ["张区", "王区", 7, 3, 2.33],
                ["王区", "张区", 8, 3 if updated else 2.5, 2.67 if updated else 3.20],
                ["王区", "王区", 1, 2, 0.50],
                ["Ａ", "Ａ", 11, 1, 11],
                ["Ａ", "𠀀", 10, 2.5, 4],
                ["𠀀", "张区", 9, 3, 3],
            ]
            generator.workbook(
                folder / "预期日报.xlsx",
                "日报",
                [[DAY], generator.COLUMNS, *rows],
                header=2,
            )


def verify_batches(host, token, epoch, destination, candidate, *, other_project):
    directory = destination / "settlement"
    directory.mkdir(mode=0o700)
    make_samples(directory)
    write(directory / "batches.json", schedule())
    evidence = run_batches(
        host, token, epoch, directory, candidate, DAY, settlement=True
    )
    evidence["isolation"] = check_isolation(host, epoch, evidence, other_project)
    write(directory / "verified.json", evidence)
    audit_batches(directory, candidate["archive"]["sha256"], evidence)
    return evidence


def check_isolation(host, epoch, evidence, foreign):
    """An authenticated request scoped to the other candidate project must fail."""
    project = evidence["project"]
    assert project and foreign and project != foreign
    records = host.call(
        "query.domain.entities",
        project_id=project,
        epoch=epoch,
        types=["construction-daily.workbook:1"],
        limit=50,
    )["records"]
    refs = {r["origin"]["root_id"]: r["data"]["output"] for r in records}
    assert {k: ref["sha256"] for k, ref in refs.items()} == evidence[
        "completed_workbooks"
    ]
    first = refs[evidence["results"][0]["root"]]
    last = refs[evidence["results"][-1]["root"]]
    denied = []
    for reference in (first, last):
        assert reference["project_id"] == project
        try:
            host.post(
                "/materials/content",
                {"project_id": foreign, "domain_epoch": epoch, "reference": reference},
            )
            raise AssertionError("A second project could access the workbook")
        except Exception as error:
            failure = error.__cause__
            if not isinstance(failure, HTTPError):
                raise
            reason = json.loads(failure.read())
            assert failure.code == 400 and reason["data"]["code"] == "blocked"
            assert "材料归属不符" in reason["message"]
            denied.append({"hash": reference["sha256"], "denial": reason})

    return {"project": project, "other_project": foreign, "denied": denied}


def audit_batches(directory, archive, evidence):
    stored = json.loads((directory / "verified.json").read_text())
    assert stored["archive"] == archive and stored["results"] == json.loads(
        json.dumps(evidence["results"])
    )
    assert stored == json.loads(json.dumps(evidence))
    rows = stored["results"]
    proof = evidence["isolation"]
    assert proof["project"] == stored["project"] != proof["other_project"]
    assert [x["hash"] for x in proof["denied"]] == [
        rows[0]["hashes"][0],
        rows[-1]["hashes"][0],
    ]
    assert all(x["denial"]["data"]["code"] == "blocked" for x in proof["denied"])
    cases = schedule()
    assert [r["name"] for r in rows] == list(cases)
    assert rows[0]["status"] == rows[-1]["status"] == "completed"
    assert stored["concurrentStarts"]
    for replay in stored["concurrentStarts"]:
        assert replay["command"] == "report-run-" + rows[0]["owner"]
        assert replay["ids"] == [rows[0]["root"]] * 2
    with tempfile.TemporaryDirectory() as tmp:
        copies = Path(tmp)
        make_samples(copies)
        previous = None
        by_revision = {}
        for index, row in enumerate(rows):
            name = row["name"]
            assert row["revision"] == index + 1
            assert row["instances"] == 1 and row["start_requests"] in (1, 2)
            if cases[name]:
                assert row["status"] == "failed" and not row["outputs"]
                assert cases[name] in row["message"]
                assert row["error"]["kind"] == "business"
                assert row["error"]["effect"] == "not_applied"
                assert rows[index + 1]["name"] == "fix-" + name
                assert previous and row["downloads"] == previous["downloads"]
            else:
                assert row["status"] == "completed" and row["outputs"]
                previous = row
                by_revision[row["root"]] = row["hashes"][0]
            assert row["unauthenticated"] in (401, 403)
            assert len(row["downloads"]) == (2 if name == "revised" else 1)
            assert previous
            for i, receipt in enumerate(row["downloads"]):
                original = rows[0] if i else previous
                assert receipt["sha256"] == row["hashes"][i] == original["hashes"][0]
                assert receipt["id"] == original["downloads"][0]["id"]
                file = directory / name / (receipt["sha256"] + ".xlsx")
                assert file.stat().st_size == receipt["bytes"]
                check_excel(
                    file.read_bytes(), receipt["sha256"], copies / original["name"]
                )
                ws = load_workbook(file)["日报"]
                values = list(ws.values)[2:]
                assert values == sorted(values, key=lambda r: r[:2])
                assert all(c.data_type == "n" for r in list(ws.rows)[2:] for c in r[2:])
                assert all(r[4].number_format == "0.00" for r in list(ws.rows)[2:])

            for idx, label in enumerate(["工程量.xlsx", "人工.xlsx"]):
                file = directory / name / label
                assert (
                    hashlib.sha256(file.read_bytes()).hexdigest()
                    == row["input_sha256"][idx]
                )
                original = load_workbook(copies / name / label).active
                actual = load_workbook(file).active
                assert list(actual.values) == list(original.values)
                assert (
                    actual.row_dimensions[2].hidden == original.row_dimensions[2].hidden
                )
        assert rows[0]["hashes"][0] != rows[-1]["hashes"][0]
        assert stored["completed_workbooks"] == by_revision
