"""A14. Challenge two independent checks with damaged copies of actual signed package results."""

import argparse
import io
import os
import tempfile
from pathlib import Path

from history import read
from history_restart import install
from upgrade import load, sha, write


def candidates(group, raw, other):
    from openpyxl import load_workbook

    edits = (
        ("double-totals",)
        if group == "public"
        else ("omit-detail", "duplicate-group", "formula", "print-area")
    )
    for edit in edits:
        book = load_workbook(io.BytesIO(raw))
        sheet = book["日报"]
        if edit == "double-totals":
            assert [c.value for c in sheet[3]] == ["一", "A", 30, 12, 2.5]
            sheet["C3"], sheet["D3"] = 60, 24
            assert sheet["E3"].value == 60 / 24
        elif edit == "omit-detail":
            assert sheet["B4"].value == "B"
            sheet.delete_rows(4)
        elif edit == "duplicate-group":
            sheet.append([c.value for c in sheet[4]])
        elif edit == "formula":
            sheet["E3"] = "=C3/D3"
        else:
            sheet.print_area = "A1:C2"
        output = io.BytesIO()
        book.save(output)
        book.close()
        yield edit, output.getvalue()
    if other:
        yield "other-day", other


def run(client, scope, proof, plan, out):
    from history_inputs import mat
    from report_materials import Invalid, material
    from report_samples import generator
    from trial import run_batch
    from verify import compare_expected, verify

    first = None
    observations = {}
    # The trial helper counts published workbooks across the disposable
    # project. Give its two successive batches distinct revision numbers.
    for revision, group in enumerate(("public", "holdout"), 1):
        generator.create_case(out, group, generator.CASES[group])
        folder = out / group
        spec = read(folder / "expected.json")
        inputs = [mat(folder / f["name"]) for f in spec["inputs"]]
        refs = [client.upload(scope, f, "input") for f in inputs]
        entity, attempt = run_batch(
            client,
            scope,
            proof["defaults"],
            refs,
            proof["domain"],
            spec["day"],
            revision,
            True,
        )
        write(folder / "events.json", attempt)
        reference = entity["data"]["output"]
        raw = client.post("/materials/content", {**scope, "reference": reference})
        (folder / "intact.xlsx").write_bytes(raw)
        assert sha(folder / "intact.xlsx") == reference["sha256"]
        expected = mat(folder / "预期日报.xlsx")

        def audit(data, inputs=inputs, spec=spec):
            return verify(
                {
                    "materials": inputs,
                    "plan": plan,
                    "day": spec["day"],
                    "output": material("actual.xlsx", data),
                }
            )

        def compare(data, expected=expected):
            return compare_expected(expected, data)

        before = {"audit": audit(raw), "comparison": compare(raw)}
        assert before["audit"]["verified"] and before["comparison"]["verified"]
        assert before["audit"]["totals"] == list(map(str, spec["expected"]["totals"]))
        assert before["comparison"]["checked_cells"] == (
            11 if group == "public" else 21
        )
        write(folder / "before.json", before)
        for alteration, copy in candidates(group, raw, first):
            test = folder / (alteration + ".xlsx")
            test.write_bytes(copy)
            failure = {"sha256": sha(test)}
            for key, operation in [("recompute", audit), ("holdout", compare)]:
                try:
                    operation(copy)
                except Invalid as error:
                    failure[key] = error.details
                else:
                    raise AssertionError((alteration, key, "accepted"))
            assert failure["holdout"]["code"] == "holdout_difference"
            if alteration == "double-totals":
                for key in ("recompute", "holdout"):
                    assert failure[key]["location"].endswith("!C3")
            observations[alteration] = failure
            print(
                "Rejected both paths",
                alteration,
                failure["holdout"]["location"],
                flush=True,
            )
        again = client.post("/materials/content", {**scope, "reference": reference})
        assert (
            again == raw
            and {"audit": audit(again), "comparison": compare(again)} == before
        )
        write(
            folder / "after.json",
            {"intact": True, "proof": before, "receipt": reference},
        )
        first = raw
    assert len(observations) == 6
    write(
        out / "verified.json",
        {"cases": observations, "archive": proof["archive_sha256"]},
    )


def main():
    p = argparse.ArgumentParser()
    for key in ("dist", "package", "out"):
        p.add_argument("--" + key, type=Path, required=True)
    args = p.parse_args()
    dist = args.dist.resolve()
    out = args.out.resolve()
    package = args.package.resolve()
    (binary,) = dist.glob("devdesk-core-host-*/devdesk-host")
    (sdk,) = dist.glob("devdesk-domain-sdk-*")
    (web,) = dist.glob("devdesk-core-web-*")
    load(sdk)
    from release_smoke import create_host

    out.mkdir(mode=0o700)
    proof = read(package / "manifest-1.json")
    assert all(
        sha(sdk / "lib/materials" / name) == digest
        for name, digest in proof["runtime_files"].items()
    )
    write(out / "inputs.json", {"manifest": proof, "host": sha(binary)})
    with (
        tempfile.TemporaryDirectory(dir=out) as temp,
        create_host(Path(temp), binary, web, docker=False) as (client, _),
    ):
        ids = install(client, package)
        scope = {"project_id": ids["project_id"], "domain_epoch": ids["epoch"]}
        run(client, scope, proof, read(package / "plan-1.json"), out)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Assertions required")
    os.umask(0o077)
    main()
