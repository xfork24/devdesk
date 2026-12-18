"""Prepare isolated J3 observations and independent fixed expected workbooks.

Pass the original released SDK with --reproduce or replay its saved artifacts
against a different SDK using --recheck. Neither mode starts a Host, edits an
intake, or supplies business rules or expected answers to a running Agent.
"""

import argparse
import base64
import json
import os
from pathlib import Path
from zipfile import ZipFile

from history import NAMES, read
from upgrade import load, sha, write


def hidden_source(original, target):
    # Preserve every other XML part, including styles, quantities and dates.
    with ZipFile(original) as source, ZipFile(target, "x") as dest:
        for item in source.infolist():
            content = source.read(item)
            if item.filename == "xl/worksheets/sheet1.xml":
                assert content.count(b'min="3" max="3"') == 1
                content = content.replace(
                    b'min="3" max="3"', b'hidden="1" min="3" max="3"'
                )
            dest.writestr(item, content)
    from openpyxl import load_workbook

    before = load_workbook(original).active
    after = load_workbook(target).active
    assert list(before.values) == list(after.values)
    assert after["C1"].value == "工程量"
    assert (
        not before.column_dimensions["C"].hidden and after.column_dimensions["C"].hidden
    )


def samples(out):
    from openpyxl import Workbook, load_workbook
    from report_samples import generator as gen

    gen.create_case(
        out,
        "correction",
        (
            "2026-12-16",
            [("一", "B", 11), ("一", "A", 26), ("一", "A", 5), ("一", "总计", 42)],
            [("一", "A", 5), ("一", "B", 4), ("一", "A", 10)],
            [["一", "A", 31, 15, 2.07], ["一", "B", 11, 4, 2.75]],
            [42, 19],
        ),
    )
    for name, day in (("second", "2026-12-20"), ("rollback", "2026-12-21")):
        gen.create_case(
            out,
            name,
            (
                day,
                [("一", "B", 12), ("一", "A", 8), ("一", "A", 6), ("一", "总计", 26)],
                [("一", "A", 9), ("一", "B", 7)],
                [["一", "A", 14, 9, 1.56], ["一", "B", 12, 7, 1.71]],
                [26, 16],
            ),
        )
    template = out / "试点模板.xlsx"
    book = Workbook()
    ws = book.active
    ws.title = "日报"
    ws.append([None, "试点施工日报"])
    ws.merge_cells("B1:E1")
    ws.append(gen.COLUMNS)
    for col in "ABCDE":
        ws.column_dimensions[col].width = 18
    ws.freeze_panes = "B3"
    book.save(template)
    for name, day, left, right, rows in (
        (
            "public",
            "2026-12-18",
            [("一", "A", 3), ("一", "A", 4), ("一", "B", 10), ("一", "小计", 17)],
            [("一", "B", 16), ("一", "A", 3)],
            [["一", "A", 7, 3, 2.333], ["一", "B", 10, 16, 0.625]],
        ),
        (
            "holdout",
            "2026-12-19",
            [("一", "B", 11), ("一", "A", 5), ("一", "A", 4), ("一", "总计", 20)],
            [("一", "A", 2), ("一", "B", 16), ("一", "A", 5)],
            [["一", "A", 9, 7, 1.286], ["一", "B", 11, 16, 0.688]],
        ),
        (
            "pilot",
            "2026-12-20",
            [("一", "B", 12), ("一", "A", 8), ("一", "A", 6), ("一", "总计", 26)],
            [("一", "A", 9), ("一", "B", 7)],
            [["一", "A", 14, 9, 1.556], ["一", "B", 12, 7, 1.714]],
        ),
    ):
        folder = out / name
        gen.workbook(
            folder / NAMES[0],
            "工程量",
            [gen.QUANTITY, *[[*r, day, "m3"] for r in left]],
        )
        gen.workbook(
            folder / NAMES[1], "人工", [gen.HOURS, *[[*r, day] for r in right]]
        )
        gen.save(folder / template.name, template.read_bytes())
        answer = load_workbook(template)
        answer.active["A1"] = day
        for index, row in enumerate(rows, 3):
            answer.active.append(row)
            answer.active.cell(index, 5).number_format = "0.000"
        answer.save(folder / "预期日报.xlsx")
        write(folder / "expected.json", {"day": day, "rows": rows})
    for name in NAMES:
        assert sha(out / "second" / name) == sha(out / "pilot" / name)


def mat(path):
    from report_materials import material

    return material(path.name, path.read_bytes())


def request(plan, day, folder):
    inputs = [mat(folder / n) for n in NAMES]
    if "template_sha256" in plan["output"]:
        inputs.append(mat(folder / "试点模板.xlsx"))
    return {"operation": "render", "day": day, "plan": plan, "materials": inputs}


def successor(plan, folder):
    revised = json.loads(json.dumps(plan))
    revised["domain"].update(revision=2, version="2.0.0")
    revised["sources"][0].update(subtotal_key="工区")
    revised["compute"].update(scale=3)
    revised["output"].update(
        template_sha256=sha(folder / "试点模板.xlsx"), capacity=501
    )
    return revised


def check_samples(plan, folder):
    from report_materials import material
    from run import process
    from verify import compare_expected, verify

    revised = successor(plan, folder)
    checks = {}
    for group in ("correction", "second", "rollback", "public", "holdout", "pilot"):
        item = folder / group
        selected = revised if (item / "试点模板.xlsx").exists() else plan
        args = request(selected, read(item / "expected.json")["day"], item)
        result = process(args)
        content = base64.b64decode(result["output_base64"])
        audit = verify({**args, "output": material("report.xlsx", content)})
        check = compare_expected(mat(item / "预期日报.xlsx"), content)
        assert (
            audit["verified"]
            and check["verified"]
            and result["sha256"] == check["actual_sha256"]
        )
        checks[group] = {**check, "plan": result["plan_digest"]}
    assert checks["second"]["actual_sha256"] != checks["pilot"]["actual_sha256"]
    return checks


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--h1", type=Path, required=True, help="Read-only frozen H1 query result"
    )
    parser.add_argument("--sdk", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--reproduce", type=Path, help="Original public sample directory")
    mode.add_argument("--recheck", type=Path, help="Saved counterexample directory")
    args = parser.parse_args()
    sdk = args.sdk.resolve()
    load(sdk)
    from inputs import Invalid
    from run import process
    from verify import verify

    out = args.out.resolve()
    out.mkdir(mode=0o700)
    data = read(args.h1)["decisions"][0]["data"]
    assert tuple(x["name"] for x in data["materials"]) == NAMES
    subject = {
        "h1": sha(args.h1),
        "sdk": {
            n: sha(sdk / "lib/materials" / n)
            for n in ["run.py", "report.py", "verify.py"]
        },
    }
    if args.reproduce:
        folder = out
        for file in data["materials"]:
            assert sha(args.reproduce / file["name"]) == file["sha256"]
        hidden_source(args.reproduce / NAMES[0], out / NAMES[0])
        (out / NAMES[1]).write_bytes((args.reproduce / NAMES[1]).read_bytes())
        samples(out / "samples")
    else:
        folder = args.recheck.resolve()
        prior = read(folder / "observed.json")
        assert prior["h1"] == subject["h1"]
        for n, digest in prior["files"].items():
            assert (folder / n).resolve().is_relative_to(folder) and sha(
                folder / n
            ) == digest
    req = request(data["plan"], data["day"], folder)
    book = folder / "legacy-output.xlsx"
    if args.reproduce:
        built = process(req)
        book.write_bytes(base64.b64decode(built.pop("output_base64")))
        audit = verify({**req, "output": mat(book)})
        assert audit["verified"] and built["sha256"] == sha(book)
        subject.update(producer=built, review=audit, unexpected_acceptance=True)
    else:
        for name, call in (
            ("producer", lambda: process(req)),
            ("review", lambda: verify({**req, "output": mat(book)})),
        ):
            try:
                call()
            except Invalid as error:
                assert error.details["location"].endswith(
                    "工程量!C1"
                ) and "隐藏" in str(error)
                subject[name] = error.details
            else:
                raise AssertionError(name + " admitted hidden quantity")
    subject["checks"] = check_samples(data["plan"], folder / "samples")
    subject["files"] = {
        str(p.relative_to(folder)): sha(p)
        for p in sorted(folder.rglob("*"))
        if p.is_file() and p.name != "observed.json"
    }
    write(out / "observed.json", subject)
    print(
        "Recorded",
        "legacy acceptance" if args.reproduce else "two independent rejections",
        sha(book),
        len(subject["checks"]),
        "sample controls",
    )


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    os.umask(0o077)
    main()
