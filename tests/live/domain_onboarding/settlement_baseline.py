"""Reproduce the old J2 calculation failure without changing the checkout.

Always use a fresh directory. Preserve the pre-implementation run separately.
"""

import argparse
import base64
import copy
import io
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from openpyxl import Workbook, load_workbook

VERSION = "a1fae5e6e893e150b7ada7a27f2d60fb90e5ad00"
ROOT = Path(__file__).resolve().parents[3]


def get(path):
    return subprocess.check_output(["git", "-C", ROOT, "show", f"{VERSION}:{path}"])


def reproduce(output_root, scratch):
    lib = scratch / "sdk/domain/lib/materials"
    lib.mkdir(parents=True)
    # Only the offline calculator and comparison paths are imported.
    for name in ("run.py", "verify.py", "inputs.py", "report.py", "plan.schema.json"):
        (lib / name).write_bytes(get("sdk/domain/lib/materials/" + name))
    generator = scratch / "tests/entrypoints/report_materials.py"
    generator.parent.mkdir(parents=True)
    generator.write_bytes(get("tests/entrypoints/report_materials.py"))
    sys.path.insert(0, str(generator.parent))
    from report_materials import Invalid, digest, excel, material, process
    from verify import compare_expected

    assert all(
        Path(sys.modules[name].__file__).parent == lib
        for name in ("run", "verify", "inputs", "report")
    )

    def write(name, b):
        if not isinstance(b, bytes):
            b = (json.dumps(b, ensure_ascii=False, indent=2) + "\n").encode()
        with (output_root / name).open("xb") as f:
            f.write(b)

    day = "2026-12-14"
    sources = [
        excel(
            "工程量",
            [
                ["项目", "工区", "工程量", "日期", "单位"],
                ["一", "A", 12.5, day, "m3"],
                ["一", "A", 18.45, day, "m3"],
                ["一", "小计", 30.95, day, "m3"],
            ],
        ),
        excel(
            "人工",
            [
                ["项目", "工区", "工时", "日期"],
                ["一", "A", 3.2, day],
                ["一", "A", 7.9, day],
            ],
        ),
    ]
    original = json.loads(get("tests/fixtures/domain-models/report-plan.json"))
    observed = base64.b64decode(
        process(
            {"operation": "render", "day": day, "materials": sources, "plan": original}
        )["output_base64"]
    )
    row = [c.value for c in load_workbook(io.BytesIO(observed))["日报"][3]]
    assert row == ["一", "A", 30.95, 11.1, 2.79], row
    results = {
        "baseline": row,
        "head": VERSION,
        "lib": {f.name: digest(f.read_bytes()) for f in lib.glob("*") if f.is_file()},
    }
    output = {
        "observed.xlsx": observed,
        "original.json": original,
        **{f["name"]: base64.b64decode(f["content_base64"]) for f in sources},
    }
    for tag, step, expected in [
        ("initial", "1", ["一", "A", 30, 12, 2.50]),
        ("final", "0.5", ["一", "A", 30, 11.5, 2.61]),
    ]:
        plan = copy.deepcopy(original)
        plan["compute"]["settlement"] = {
            "left": {"mode": "floor", "increment": "1"},
            "right": {"mode": "ceil", "increment": step},
        }
        book = Workbook()
        ws = book.active
        ws.title = "日报"
        ws.append([day])
        ws.append(plan["output"]["columns"])
        ws.append(expected)
        ws.freeze_panes = "A3"
        ws["E3"].number_format = "0.00"
        data = io.BytesIO()
        book.save(data)
        results[tag] = {"expected": expected}
        try:
            process({"operation": "compile", "plan": plan})
        except Invalid as exc:
            assert exc.details["code"] == "invalid_plan", exc.details
            results[tag]["compile"] = exc.details
        else:
            raise AssertionError("compiled")
        try:
            compare_expected(material("expected.xlsx", data.getvalue()), observed)
        except Invalid as exc:
            assert exc.details["code"] == "holdout_difference" and exc.details[
                "location"
            ].endswith("!C3"), exc.details
            results[tag]["comparison"] = exc.details
        else:
            raise AssertionError("no difference")
        output[tag + ".json"] = plan
        output[tag + ".xlsx"] = data.getvalue()
    for name, data in output.items():
        write(name, data)
    results["files"] = {
        f.name: digest(f.read_bytes()) for f in sorted(output_root.glob("*"))
    }
    write("failure.json", results)
    print(results["final"])


if __name__ == "__main__":
    assert __debug__
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    destination = parser.parse_args().output.resolve()
    destination.mkdir(mode=0o700, parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory() as directory:
        reproduce(destination, Path(directory).resolve())
