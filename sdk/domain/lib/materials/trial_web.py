"""Optional managed browser exercise. Only generated inputs enter the trial UI."""

import base64
import datetime as dt
import io
import json
import os
import subprocess
import tempfile
from pathlib import Path

from inputs import Invalid, digest, require
from openpyxl import Workbook, load_workbook
from verify import verify


def _material(name, content):
    return {
        "name": name,
        "sha256": digest(content),
        "content_base64": base64.b64encode(content).decode(),
    }


def _tie_denominator(plan, rows):
    # 10**s / 2**(s+1) = 5**s / 2, exactly halfway at precision s.
    # Keep at least one positive right-hand value in the other group.
    calc = plan["compute"]
    divisor = 2 ** (calc["scale"] + 1)
    if (
        calc["op"] == "divide"
        and not calc.get("settlement")
        and plan["output"].get("capacity", 2) >= 2
        and rows >= 2
        and divisor < rows * 8
    ):
        return divisor


def _inputs(folder, request, revision, rows):
    """Keep aggregate totals stable while exercising a rounding boundary."""
    files = []
    divisor = _tie_denominator(request["plan"], rows)
    excluded = {
        label
        for source in request["plan"]["sources"]
        for label in source.get("subtotal_labels", [])
    }
    for index, source in enumerate(request["plan"]["sources"]):
        doc = Workbook()
        sheet = doc.active
        sheet.title = source["sheet"]
        labels = [*source["keys"], source["date"], source["value"]]
        if "unit_column" in source:
            labels.append(source["unit_column"])
        for i, label in enumerate(labels, 1):
            sheet.cell(source.get("header", 1), i, label)
        count = rows + int(index == 0 and revision > 3)
        group, boundary = "trial-1", "trial-0"
        while group in excluded:
            group += "x"
        while boundary in excluded:
            boundary += "x"
        for row in range(count):
            day = request["day"]
            if revision == 5 and index == 0 and row == count - 1:
                date = dt.date.fromisoformat(day)
                day = (
                    date + dt.timedelta(days=1 if date < dt.date.max else -1)
                ).isoformat()
            key, value = group, 7 + index
            if divisor:
                if row == 0:
                    key, value = boundary, (1, divisor)[index]
                elif index == 1:
                    each, extra = divmod(8 * rows - divisor, rows - 1)
                    value = each + int(row <= extra)
                elif row == 1:
                    value += 6  # move the rest of the first left reading here
            values = [key] * len(source["keys"]) + [day, value]
            if "unit_column" in source:
                values.append(source["unit"])
            sheet.append(values)
        name = f"batch-{revision}-{index}.xlsx"
        buf = io.BytesIO()
        doc.save(buf)
        data = buf.getvalue()
        (folder / name).write_bytes(data)
        files.append({"name": name, "sha256": digest(data), "rows": count})
    return {"revision": revision, "files": files, "reject": revision == 5}


def probe(client, token, root, project, request, refs, reference):
    """A trusted installation opts in. No browser path or script comes from a package."""
    require(
        all(
            Path(os.environ.get(key, "")).is_absolute()
            and Path(os.environ[key]).is_file()
            for key in ("DEVDESK_TRIAL_PLAYWRIGHT", "DEVDESK_TRIAL_BROWSER_BIN")
        ),
        "缺少受管浏览器或 Playwright",
        code="trial_unavailable",
    )
    size = os.environ.get("DEVDESK_TRIAL_ROWS", "500")
    require(
        size.isascii()
        and size.isdecimal()
        and len(size) <= 4
        and 1 <= int(size) <= 2000,
        "浏览器试装行数须在 1 至 2000 之间",
    )
    rows = int(size)
    plan = request["plan"]
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        folder = Path(tmp)
        inputs = [_inputs(folder, request, revision, rows) for revision in (3, 4, 5)]
        payload = {
            "origin": client.origin,
            "token": token,
            "project": project,
            "domain": plan["domain"]["id"],
            "day": request["day"],
            "rows": rows,
            "inputs": inputs,
            "original": {
                "inputs": [{k: ref[k] for k in ("name", "sha256")} for ref in refs[:2]],
                "sha256": reference["sha256"],
            },
        }
        driver = Path(__file__).resolve().with_name("trial-web.mjs")
        completed = subprocess.run(
            ["node", driver],
            input=json.dumps(payload).encode(),
            cwd=folder,
            capture_output=True,
            check=False,
            timeout=210,
        )
        if completed.returncode:
            # Keep credentials, document content and local paths out of receipts.
            raise Invalid(
                "浏览器试装未完成，请核对原表、修订、取件和失败留存",
                code="trial_failed",
            )
        record = json.loads(completed.stdout)
        require(
            record["rows"] == rows and len(record["results"]) == 3, "缺少浏览器试装记录"
        )
        epoch = client.call("query.domain.active")["epoch"]
        for batch, result in zip(inputs, record["results"], strict=True):
            view = client.call(
                "query.domain.workflow",
                project_id=project,
                epoch=epoch,
                execution_id=result["execution_id"],
            )["runtime"]
            supplied = view["inputs"]["request"]
            hashes = [file["sha256"] for file in batch["files"]]
            require(
                view["owner_id"] == result["owner_id"]
                and supplied["day"] == request["day"]
                and result["revision"] == supplied["revision"] == batch["revision"]
                and [f["sha256"] for f in supplied["materials"][:2]] == hashes,
                "浏览器试装实际执行与原件不符",
            )
            result["inputs"] = hashes
            result["counts"] = [f["rows"] for f in batch["files"]]
            if batch["reject"]:
                require(
                    view["status"] != "completed"
                    and any(
                        "业务日期与报表日不一致" in (s.get("reason") or "")
                        for s in view["steps"]
                    )
                    and not any(s["outputs"] for s in view["steps"]),
                    "更正错误未被拦截",
                )
                continue
            materials = [
                _material(f["name"], (folder / f["name"]).read_bytes())
                for f in batch["files"]
            ]
            output = _material(
                "report.xlsx",
                (folder / f"{batch['revision']}-result.xlsx").read_bytes(),
            )
            require(
                view["status"] == "completed" and output["sha256"] == result["sha256"],
                "下载回执与受测成品不符",
            )
            audit = verify(
                {
                    "plan": plan,
                    "day": request["day"],
                    "output": output,
                    "materials": materials + request["materials"][2:],
                }
            )
            divisor = _tie_denominator(plan, rows)
            require(
                audit["verified"]
                and audit["included"] == result["counts"]
                and audit["row_count"] == (2 if divisor else 1),
                "浏览器试装未完整计算全部输入",
            )
            result.update(totals=audit["totals"], verified=True)
            if divisor:
                # Read the actual downloaded cells only after the independent
                # verifier has checked their values, format and sort order.
                sheet = load_workbook(folder / f"{batch['revision']}-result.xlsx")[
                    plan["output"]["sheet"]
                ]
                row = sheet[plan["output"]["header"] + 1][
                    : len(plan["output"]["columns"])
                ]
                require(
                    [c.value for c in row[-3:-1]] == [1, divisor], "舍入边界分组不符"
                )
                result["rounding_probe"] = {
                    "left": 1,
                    "right": divisor,
                    "cell": row[-1].coordinate,
                    "value": row[-1].value,
                    "format": row[-1].number_format,
                    "rounding": plan["compute"].get("rounding", "half_up"),
                }
        first, second, _ = record["results"]
        require(
            first["sha256"] != second["sha256"] and first["totals"] != second["totals"],
            "更正后未观察到合计变化",
        )
        record.update(
            source="isolated_host_browser",
            original_download=reference["sha256"],
            retained_revisions=[1, 3, 4],
            current_after_rejection=4,
        )
        scope = {"project_id": project, "domain_epoch": epoch}
        record["rpc_rejections"] = rejection_cases(
            client, folder, scope, plan, request["day"], inputs[0], refs[2:]
        )
        return record


def rejection_cases(client, folder, scope, plan, day, sample, templates):
    # These are direct Host calls, separate from the three browser submissions.
    from trial import run_batch

    left, right = plan["sources"]
    cases = {
        "missing": "必需值为空",
        "formula": "存在公式或错误值",
        "empty": "无可汇总的明细",
        "unpaired": "关联键在另一张表中缺失",
    }
    if left.get("hidden", "reject") == "reject":
        cases["hidden"] = "发现隐藏行"
        cases["column"] = "必需字段位于隐藏列"
    if not left.get("allow_negative", False):
        cases["negative"] = "未允许负值冲销"
    if left.get("unit_column"):
        cases["unit"] = "计量单位不符"
    if plan["compute"]["op"] == "divide":
        cases["zero"] = "分母为零"

    defaults = client.call("query.domain.active")["defaults"]
    proofs = []
    for revision, (case, reason) in enumerate(cases.items(), 6):
        index = int(case == "zero")
        files = []
        for n, file in enumerate(sample["files"]):
            source = (left, right)[n]
            doc = load_workbook(folder / file["name"])
            sheet = doc.active
            first = source.get("header", 1) + 1
            sheet.delete_rows(first + 1, sheet.max_row - first)
            cell = sheet.cell(first, len(source["keys"]) + 2)
            if index == n:
                if case == "hidden":
                    sheet.row_dimensions[first].hidden = True
                elif case == "column":
                    sheet.column_dimensions[cell.column_letter].hidden = True
                elif case == "empty":
                    sheet.delete_rows(first, 1)
                elif case == "unit":
                    sheet.cell(first, cell.column + 1).value = source["unit"] + "-other"
                elif case == "unpaired":
                    unmatched = "unpaired-" + str(revision)
                    while unmatched in source.get("subtotal_labels", []):
                        unmatched += "x"
                    sheet.cell(first, 1).value = unmatched
                else:
                    cell.value = {
                        "negative": -5,
                        "zero": 0,
                        "missing": None,
                        "formula": "=2+3",
                    }[case]
            buf = io.BytesIO()
            doc.save(buf)
            files.append(
                client.upload(
                    scope, _material(f"{case}-{n}.xlsx", buf.getvalue()), "input"
                )
            )
        _, rejected = run_batch(
            client,
            scope,
            defaults,
            files + templates,
            plan["domain"],
            day,
            revision,
            True,
            reject=reason,
        )
        proofs.append(
            {
                "case": case,
                "execution_id": rejected["execution_id"],
                "reason": reason,
                "outputs": len(rejected["workbooks"]),
                "input": files[index]["sha256"],
            }
        )
    return proofs
