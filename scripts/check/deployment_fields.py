"""The table of the fields of a production deployment, made from its published schema."""

import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCHEMA = ROOT / "schemas/runtime-deployment.schema.json"
PAGE = ROOT / "docs/runtime/configuration.md"
START = "<!-- deployment-fields:start -->"
END = "<!-- deployment-fields:end -->"
# Sections whose tables explain fields in their own words.
PROSE = (
    ("deployment.md", "编写配置"),
    ("agent-executor.md", "配置"),
    ("capabilities.md", "材料与 OCR"),
    ("storage-and-recovery.md", "保留与清理"),
)
KINDS = {"integer": "整数", "number": "数字", "boolean": "布尔", "string": "文本"}


def whole(document, schema):
    """A schema with what its `$ref` says, like `schema_report.rs`."""
    if "$ref" not in schema:
        return schema
    base = whole(document, document["$defs"][schema["$ref"].rsplit("/", 1)[-1]])
    return {**base, **{key: value for key, value in schema.items() if key != "$ref"}}


def target(schema):
    """The definition behind a field, its entries or its items, if it has fields of its own."""
    for part in (schema, schema.get("additionalProperties"), schema.get("items")):
        if isinstance(part, dict) and "$ref" in part:
            return part["$ref"].rsplit("/", 1)[-1]
    return None


def bounds(schema, low, high, unit=""):
    least, most = schema.get(low), schema.get(high)
    if least is None and most is None:
        return ""
    if most is None:
        return f"，不小于 {least}{unit}"
    return f"，{least} 到 {most}{unit}" if least is not None else f"，不大于 {most}{unit}"


def kind(document, schema):
    link = target(schema)
    fields = link and "properties" in document["$defs"][link]
    named = f"[{link}](#{link.lower()})" if fields else None
    full = whole(document, schema)
    if "const" in full:
        return f"固定为 `{json.dumps(full['const'])}`"
    if "enum" in full:
        return "、".join(f"`{value}`" for value in full["enum"])
    if full["type"] == "object":
        entries = full.get("additionalProperties")
        if isinstance(entries, dict):
            return "映射，每一项为" + (named or kind(document, entries))
        return named or "对象"
    if full["type"] == "array":
        return "数组，每一项为" + (named or kind(document, full["items"]))
    if "x-expected" in full:
        return full["x-expected"]
    return KINDS[full["type"]] + bounds(full, "minimum", "maximum")


def safe(cell):
    return cell.replace("|", "&#124;").replace("<", "&lt;")


def rows(document, name):
    schema = document["$defs"][name]
    required = schema.get("required", [])
    roles = name == "Deployment"
    lines = ["| 字段 |" + (" 角色 |" if roles else "") + " 类型与取值 | 说明 |"]
    lines.append("|---|" + ("---|" if roles else "") + "---|---|")
    for field, given in schema["properties"].items():
        full = whole(document, given)
        note = given.get("description", full.get("description", "")).rstrip("。")
        if field in required:
            note = "必填。" + note
        if full.get("default") not in (None, False):
            note += f"。默认 `{full['default']}`"
        who = "、".join(role.capitalize() for role in full.get("x-roles", [])) or "全部"
        cells = [f"`{field}`", *([who] if roles else []), kind(document, given), note]
        lines.append("| " + " | ".join(safe(cell) for cell in cells) + " |")
    return lines


def table(document):
    order, seen = ["Deployment", "Executor", "Owner"], set()
    blocks = []
    while order:
        name = order.pop(0)
        schema = document["$defs"][name]
        if name in seen or "properties" not in schema:
            continue
        seen.add(name)
        blocks += [f"### {name}", schema["description"], "\n".join(rows(document, name))]
        links = [target(whole(document, given)) or target(given) for given in schema["properties"].values()]
        order += [link for link in links if link]
    return START + "\n\n" + "\n\n".join(blocks) + "\n\n" + END


def names(document):
    """Every field with its place, and by itself."""
    known = set()
    for schema in document["$defs"].values():
        for field, given in schema.get("properties", {}).items():
            inner = target(given)
            known.add(field)
            for more in document["$defs"].get(inner, {}).get("properties", {}):
                known.add(f"{field}.{more}")
    return known


def described(document):
    """Fields of other pages that the schema does not know."""
    known, errors = names(document), []
    for page, heading in PROSE:
        text = (PAGE.parent / page).read_text()
        _, found, section = text.partition(f"\n## {heading}\n")
        if not found:
            errors.append(f"docs/runtime/{page}: no section {heading} with fields")
        section = section.split("\n## ", 1)[0]
        table = r"(?m)^\| (?:字段|配置) \|.*\n\|[-| ]+\n((?:\|.*\n)+)"
        for block in re.findall(table, section):
            for line in block.splitlines():
                for name in re.findall(r"`([a-z_.]+)`", line.split("|")[1].split("。")[0]):
                    if name not in known:
                        errors.append(f"docs/runtime/{page}: `{name}` is not in {SCHEMA.name}")
    return errors


def check(write=False):
    document = json.loads(SCHEMA.read_text())
    errors = described(document)
    text = PAGE.read_text()
    if text.count(START) != 1 or text.count(END) != 1:
        return [*errors, f"{PAGE.relative_to(ROOT)}: invalid deployment-fields markers"]
    before, rest = text.split(START)
    updated = before + table(document) + rest.split(END)[1]
    if updated != text:
        if write:
            PAGE.write_text(updated)
        else:
            errors.append(f"{PAGE.relative_to(ROOT)}: field table is stale; run with --write")
    return errors
