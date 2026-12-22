"""The plan skeletons and references in the current skills follow the default workflow.

A manager copies a skeleton verbatim, so one outdated delivery revision makes every plan it
composes fail. Each reference a current skill names must be the revision the package's default
workflows use, or the newest one where they do not use that record; a skeleton node that has
the name of a default step also delivers and runs what that step does."""
import json
import re
from pathlib import Path

REFERENCE = re.compile(r"[a-z][a-z0-9_-]*(?:\.[a-z0-9_-]+)*:\d+")
FENCED = re.compile(r"```json\n(.*?)\n```", re.S)


def split(reference):
    identity, _, revision = reference.rpartition(":")
    return identity, int(revision)


def records(catalog):
    manifest = json.loads((catalog / "manifest.json").read_text())
    return [(catalog / name, json.loads((catalog / name).read_text()))
            for files in manifest["types"].values() if isinstance(files, list) for name in files]


def workflow_steps(value):
    """Every step with an executor, in the order the workflow states them."""
    if isinstance(value, dict):
        if "key" in value and isinstance(value.get("executor"), dict):
            yield value
        for child in value.values():
            yield from workflow_steps(child)
    elif isinstance(value, list):
        for child in value:
            yield from workflow_steps(child)


def runs(step):
    """What a step or a skeleton node uses, in one form."""
    executor = step.get("executor") or step
    deliveries = step.get("outputs") or {"result": {"delivery_ref": step.get("delivery_ref")}}
    return {"role_ref": executor.get("role_ref"), "tool_ref": executor.get("tool_ref"),
            "delivery_ref": deliveries.get("result", {}).get("delivery_ref")}


def skeletons(text):
    for block in FENCED.findall(text):
        try:
            plan = json.loads(block)
        except ValueError:
            continue
        if isinstance(plan, dict) and isinstance(plan.get("nodes"), list):
            yield plan


def problems(package, shared):
    """`shared` are the kernel catalogs a package may name."""
    own = records(package / "catalog")
    everything = own + [entry for catalog in shared for entry in records(catalog)]
    newest, latest = {}, {}
    for path, record in everything:
        identity, revision = record["identity"], record["revision"]
        if revision > newest.get(identity, 0):
            newest[identity], latest[identity] = revision, (path, record)
    defaults = json.loads((package / "catalog/defaults.json").read_text())
    workflows = {field: latest[split(defaults[field])[0]][1]["data"]
                 for field in ("workflow_ref", "task_workflow_ref") if field in defaults}
    used = {}
    for data in workflows.values():
        for reference in REFERENCE.findall(json.dumps(data)):
            identity, revision = split(reference)
            used.setdefault(identity, set()).add(revision)
    steps = {step["key"]: runs(step) for step in workflow_steps(workflows["workflow_ref"])}

    found = []
    mine = {record["identity"] for _, record in own}
    for identity in sorted(mine):
        path, record = latest[identity]
        if record["type"] != "skill":
            continue
        attached = record["data"].get("body_file")
        text = (path.parent / attached).read_text() if attached else record["data"].get("body", "")
        for reference in sorted(set(REFERENCE.findall(text))):
            named, revision = split(reference)
            if named not in newest:
                continue
            wanted = used.get(named) or {newest[named]}
            if revision not in wanted:
                found.append(f"{identity} names {reference}, current work uses {sorted(wanted)}")
        for plan in skeletons(text):
            for node in plan["nodes"]:
                step = steps.get(node.get("key"))
                node = {**runs(node), "key": node.get("key")}
                kind = "role_ref" if node["role_ref"] else "tool_ref"
                if step is None or not step[kind]:
                    continue
                for field in (kind, "delivery_ref"):
                    if node[field] != step[field]:
                        found.append(f"{identity}: skeleton node {node['key']} has {field} {node[field]}, "
                                     f"the default workflow has {step[field]}")
    return found


def check(root, package):
    found = problems(root / "plugins" / package, [root / "kernel/core", root / "kernel/engineering"])
    if found:
        raise ValueError(f"{package}: skills and the default workflow disagree:\n  " + "\n  ".join(found))
    print(f"check-defaults: the skills of {package} name the revisions its default workflow uses")
