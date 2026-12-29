#!/usr/bin/env python3
"""Check every current Delivery and the Specs behind it against a running Host with `query.spec_lint`.

For each Delivery a conforming value is built from its content schema and must pass; one value per kind of
defect must be refused, and the refusal must say where. The command reads only.

    python3 tests/live/specification_matrix.py URL PROJECT_ID [--json FILE]"""
import argparse
import copy
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HEX = "0123456789abcdef"
TEXTS = ("内容", "a", "sample", "R1", "owner/name", "/steps/0/key", HEX * 2 + HEX[:8], HEX * 4)


def text(schema):
    """The first sample text a string schema accepts."""
    low, high = schema.get("minLength", 0), schema.get("maxLength", 1 << 20)
    for item in TEXTS:
        value = item if len(item) >= low else item * (low // len(item) + 1)
        if len(value) <= high and re.search(schema.get("pattern", ""), value):
            return value
    raise ValueError(f"没有样本文字满足 {schema}")


def merge(left, right):
    """Combine two object schemas far enough to build one value for both."""
    joined = {**left, **right}
    for key in ("properties",):
        names = {**left.get(key, {}), **right.get(key, {})}
        both = left.get(key, {}).keys() & right.get(key, {}).keys()
        joined[key] = {n: merge(left[key][n], right[key][n]) if n in both else v for n, v in names.items()}
    joined["required"] = list(dict.fromkeys([*left.get("required", []), *right.get("required", [])]))
    return joined


def sample(schema, seed=0):
    """A value the schema accepts, checked by the caller with a real validator."""
    for key in ("allOf",):
        for part in schema.get(key, []):
            if "if" not in part:
                schema = merge({k: v for k, v in schema.items() if k != key}, part)
    for key in ("oneOf", "anyOf"):
        if schema.get(key):
            return sample(merge({k: v for k, v in schema.items() if k != key}, schema[key][0]), seed)
    if "const" in schema:
        return schema["const"]
    if schema.get("enum"):
        return schema["enum"][0]
    kind = schema.get("type")
    kind = next((k for k in kind if k != "null"), "null") if isinstance(kind, list) else kind
    if kind == "object" or (kind is None and schema.get("properties")):
        names = schema.get("properties", {})
        value = {n: sample(names.get(n, {}), seed) for n in schema.get("required", [])}
        return value
    if kind == "array":
        items = schema.get("items", {})
        count = max(schema.get("minItems", 0), 1 if "contains" in schema else 0)
        if "contains" in schema:
            items = merge(items, schema["contains"])
        return [distinct(sample(items, i), i) for i in range(count)]
    if kind in ("integer", "number"):
        return max(schema.get("minimum", 1), 1) if schema.get("maximum", 1) >= 1 else schema["maximum"]
    return {"boolean": True, "null": None}.get(kind, None) if kind in ("boolean", "null") else text(schema)


def distinct(value, index):
    return value + str(index) if index and isinstance(value, str) and value in TEXTS[:3] else value


def defects(schema, value):
    """Named changes that each break one rule of an object schema."""
    if not isinstance(value, dict):
        return {"类型错误": 7}
    broken = {"类型错误": "不是对象"}
    if schema.get("required"):
        name = schema["required"][0]
        broken["缺少必填字段"] = {k: v for k, v in value.items() if k != name}
        wrong = copy.deepcopy(value)
        wrong[name] = 7 if not isinstance(value[name], (int, float)) or isinstance(value[name], bool) else "x"
        broken["字段类型错误"] = wrong
    if schema.get("additionalProperties") is False:
        broken["多余字段"] = {**value, "unexpected_field": 1}
    return broken


def headings(specs):
    return [h for s in specs for c in s["data"]["checks"] if (c.get("assertion") or {}).get("type") == "required_sections"
            for h in c["assertion"]["headings"]]


def examine(rpc, record, specs):
    data = record["data"]
    schema = data.get("content_schema") or {}
    made_by = (data.get("producer") or {}).get("tools", [])
    if data["format"] == "markdown" and not schema:
        names = headings(specs)
        good = "\n\n".join(f"## {n}\n\n内容" for n in names) or "# 标题\n\n内容"
        bad = {"类型错误": {"text": 1}, **({"缺少章节": good.replace(f"## {names[0]}", "## 其他")} if names else {})}
    elif not schema and made_by:
        # The platform accepts only a receipt of these tools, so their output schema is the format.
        good, bad = {}, {}
    else:
        good = sample(schema)
        bad = defects(schema, good)
    run = lambda value: rpc("query.spec_lint", {"delivery_ref": record["id"], "value": value})
    accepted = run(good)
    row = {"delivery": record["id"], "format": data["format"], "specs": accepted["spec_refs"],
           "checks": len(accepted["checks"]), "accepted": accepted["structure_valid"], "refused": {}, "made_by": made_by,
           "problems": []}
    if not accepted["structure_valid"]:
        row["problems"].append("合格样本被拒：" + json.dumps(
            [accepted["format_schema_error"], [c for c in accepted["checks"] if c["passed"] is False]], ensure_ascii=False)[:600])
    if not accepted["spec_refs"]:
        row["problems"].append("没有关联 Spec")
    for name, value in bad.items():
        report = run(value)
        reason = (report["format_schema_error"] or {}).get("message", "")
        failed = [c["key"] for c in report["checks"] if c["passed"] is False]
        row["refused"][name] = reason[:200] or "、".join(failed)
        if report["structure_valid"]:
            row["problems"].append(f"不合格样本被接受：{name}")
        elif not reason and not failed:
            row["problems"].append(f"拒绝时没有说明原因：{name}")
    return row


def listed(rpc, kind):
    """All current records of a kind; the Host returns them in pages."""
    records = []
    while True:
        page = rpc("query.configurations", {"kind": kind, "include_history": False, "limit": 100, "offset": len(records)})
        records += page["records"]
        if not page["records"] or len(records) >= page["total"]:
            return records


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("url")
    parser.add_argument("project", nargs="?", help="omit for the public configuration")
    parser.add_argument("--epoch", type=int, help="domain epoch of the project's package")
    parser.add_argument("--json", type=Path)
    args = parser.parse_args()
    from client import Client
    client = Client(args.url, args.project, domain_epoch=args.epoch)
    records = [r for kind in ("delivery_type", "spec", "tool") for r in listed(client.rpc, kind)]
    by_id = {r["id"]: r for r in records}
    rows = []
    for record in sorted((r for r in records if r["type"] == "delivery_type"), key=lambda r: r["id"]):
        specs = [by_id[i] for i in record.get("spec_refs", []) if i in by_id]
        try:
            rows.append(examine(client.rpc, record, specs))
        except Exception as error:  # one unusable record must not hide the others
            rows.append({"delivery": record["id"], "problems": [f"{type(error).__name__}: {error}"]})
    tools = {}
    for record in records:
        if record["type"] == "tool":
            tools.setdefault(record["data"].get("qualified_name"), record["data"])
    for row in rows:
        if not row.get("refused") and not row["problems"]:
            loose = [t for t in row["made_by"] if t in tools and not tools[t].get("output_schema")]
            absent = [t for t in row["made_by"] if t not in tools]
            row["problems"] += [f"产出工具没有输出格式：{t}" for t in loose] + [f"产出工具不在目录：{t}" for t in absent]
    used = {s for r in rows for s in r.get("specs", [])}
    unused = sorted(r["id"] for r in records if r["type"] == "spec" and r["id"] not in used)
    if args.json:
        args.json.write_text(json.dumps({"deliveries": rows, "specs_used": sorted(used), "specs_not_in_delivery": unused},
                                        ensure_ascii=False, indent=2) + "\n")
    bad = [r for r in rows if r["problems"]]
    for row in bad:
        print(row["delivery"], *row["problems"], sep="\n    ")
    refused = sum(len(r.get("refused", {})) for r in rows)
    print(f"交付类型 {len(rows)}，合格样本通过 {sum(r.get('accepted') is True for r in rows)}，不合格样本 {refused}，"
          f"有问题 {len(bad)}；交付使用的 Spec {len(used)}，其余 Spec {len(unused)}")
    return bool(bad)


if __name__ == "__main__":
    sys.exit(main())
