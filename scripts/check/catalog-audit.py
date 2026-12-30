#!/usr/bin/env python3
"""Audit what the default roles of the kernel and the two built-in packages select.

check-defaults.py proves that references resolve. This prints the full selection behind every default
role binding and reports selections that resolve and are still wrong. A deliberate one is listed with its
reason in catalog-audit-exceptions.json.

    python3 scripts/check/catalog-audit.py [--json] [--full]"""
import argparse
import importlib.util
import json
import re
import sys
from dataclasses import asdict, dataclass, field
from fnmatch import fnmatchcase
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
CATALOGS = ("kernel/core", "kernel/engineering", "kernel/core-workspace",
            "plugins/software-development/catalog", "plugins/domain-onboarding/catalog")
COVERAGE = HERE / "role-coverage.json"
EXCEPTIONS = HERE / "catalog-audit-exceptions.json"
RULES = {
    "missing-spec": "能力没有选 Spec",
    "missing-default-tool": "默认工具修订不在目录里",
    "native-tool": "原生工具组与 Harness 不匹配",
    "default-capability": "包的默认能力与岗位绑定不一致",
    "default-trio": "包的默认模型或 Harness 与默认能力不一致",
    "binding-role": "岗位绑定的智能体不担任该岗位",
    "outdated-binding": "岗位绑定的不是最新智能体",
    "outdated-tool": "当前智能体持有旧的工具修订",
    "outdated-text": "技能正文引用了旧修订",
    "skill-tool": "技能要求调用能力没有的平台工具",
    "unused-exception": "例外已经没有对应的问题",
}


def script(name):
    """A sibling check, loaded by path because its name is not an identifier."""
    spec = importlib.util.spec_from_file_location(name.replace("-", "_"), HERE / f"{name}.py")
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


defaults_check = script("check-defaults")
split = defaults_check.split


@dataclass(frozen=True)
class Finding:
    rule: str
    subject: str
    detail: str
    reason: str = ""


@dataclass(frozen=True)
class Selection:
    package: str
    role: str
    agent: str
    capability: str
    model: str
    harness: str
    tools: tuple
    skills: tuple
    specs: tuple
    improvement: tuple


@dataclass(frozen=True)
class Catalog:
    path: str
    records: dict  # reference -> record
    defaults: dict
    guidance: dict  # skill reference -> text
    archived: frozenset


REFERENCE = re.compile(r"(?<![\w.-])[a-z][a-z0-9_.-]*[a-z0-9]:\d+(?![\w.-])")


@dataclass(frozen=True)
class Report:
    selections: list
    findings: list
    excused: list = field(default_factory=list)


def load(root, relative):
    directory = root / relative
    manifest = json.loads((directory / "manifest.json").read_text())
    records, guidance = {}, {}
    for path in (directory / name for names in manifest["types"].values() for name in names):
        record = json.loads(path.read_text())
        reference = f"{record['identity']}:{record['revision']}"
        records[reference] = record
        if record["type"] == "skill":
            body = record["data"].get("body_file")
            guidance[reference] = (path.parent / body).read_text() if body else record["data"].get("body", "")
    return Catalog(relative, records, json.loads((directory / manifest["defaults"]).read_text()), guidance,
                   frozenset(manifest.get("archived_sources", [])))


def newest(records):
    """Identity -> the reference of its latest revision."""
    latest = {}
    for reference in records:
        identity, revision = split(reference)
        if revision > split(latest.get(identity, f"{identity}:0"))[1]:
            latest[identity] = reference
    return latest


def bindings(catalog):
    return catalog.defaults.get("role_agent_bindings", {})


def current_agents(catalogs, records):
    """The agents that guide new runs: the latest of each identity and whatever a default binds.

    A default may go on binding an earlier revision of a role for the workflows released with it."""
    archived = frozenset().union(*(c.archived for c in catalogs))
    live = {r: s for r, s in records.items() if s["type"] == "agent" and r not in archived}
    bound = {bindings(catalog)[role] for catalog in catalogs for role in newest(bindings(catalog)).values()}
    return {reference: records[reference] for reference in sorted(set(newest(live).values()) | bound)}


def selection(catalog, role, agent, records):
    capability = records[records[agent]["capability_ref"]]
    return Selection(catalog.path, role, agent, records[agent]["capability_ref"], capability["model_ref"],
                     capability["harness_ref"], tuple(capability.get("tools", [])), tuple(capability.get("skills", [])),
                     tuple(capability.get("spec_refs", [])),
                     tuple(capability["data"].get("improvement", {}).get("targets", [])))


def capability_findings(agent, capability, records, latest):
    """What a capability selects wrongly by itself."""
    identity = agent["identity"]
    if not capability.get("spec_refs"):
        yield Finding("missing-spec", identity, agent["role_ref"])
    provider = records[capability["harness_ref"]]["data"]["provider"]
    for tool in capability.get("tools", []):
        data = records[tool]["data"]
        # The domain crate reads a native group without a provider as Codex.
        if data.get("implementation") == "harness.native" and data.get("harness_provider", "codex") != provider:
            yield Finding("native-tool", f"{identity} {tool}", f"Harness 是 {provider}")
        if tool != latest[split(tool)[0]]:
            yield Finding("outdated-tool", f"{identity} {tool}", f"最新是 {latest[split(tool)[0]]}")


def told_findings(agent, capability, guidance, names, coverage):
    """The platform tools a carried skill tells the agent to call and the capability lacks."""
    rule = next((r for prefix, r in coverage["specialists"].items() if agent["identity"].startswith(prefix)),
                coverage["roles"].get(split(agent["role_ref"])[0], {}))
    held = {names.get(tool) for tool in capability.get("tools", [])} | set(rule.get("not_its_call", []))
    for skill in capability.get("skills", []):
        for name in sorted(defaults_check.told_to_call(guidance.get(skill, ""), names) - held):
            yield Finding("skill-tool", f"{agent['identity']} {name}", f"{skill} 提到它")


def text_findings(capability, guidance, latest):
    """A step freezes the latest revision, so a number left behind in the text is refused when it is used."""
    for skill in capability.get("skills", []):
        for reference in sorted(set(REFERENCE.findall(guidance.get(skill, "")))):
            current = latest.get(split(reference)[0])
            if current and current != reference:
                yield Finding("outdated-text", f"{skill} {reference}", f"最新是 {current}")


def binding_findings(catalog, records):
    for role, reference in bindings(catalog).items():
        agent = records[reference]
        if agent["role_ref"] != role:
            yield Finding("binding-role", role, f"{reference} 担任 {agent['role_ref']}")
        newer = newest(r for r, s in records.items() if s["type"] == "agent" and s["identity"] == agent["identity"]
                       and s["role_ref"] == role and s["revision"] > agent["revision"])
        for found in newer.values():
            yield Finding("outdated-binding", role, f"绑定 {reference}，最新是 {found}")


def default_findings(catalog, records):
    defaults = catalog.defaults
    for place, tools in defaults.get("tool_selections", {}).items():
        for tool in tools:
            if tool not in records:
                yield Finding("missing-default-tool", f"{place} {tool}", f"{catalog.path}/defaults.json")
    if not (reference := defaults.get("capability_ref")):
        return
    capability = records[reference]
    # A capability need not name its roles; the agents that carry it do.
    serving = [s["role_ref"] for s in records.values() if s["type"] == "agent" and s["capability_ref"] == reference]
    for role in dict.fromkeys([*capability.get("role_refs", []), *serving]):
        bound = bindings(catalog).get(role)
        if bound and records[bound]["capability_ref"] != reference:
            yield Finding("default-capability", capability["identity"], f"{role} 绑定的能力是 {records[bound]['capability_ref']}")
    for name in ("model_ref", "harness_ref"):
        if name in defaults and defaults[name] != capability[name]:
            yield Finding("default-trio", f"{capability['identity']} {name}", f"默认值是 {defaults[name]}，能力是 {capability[name]}")


def excuse(findings, exceptions):
    """Split the findings into open ones and those an exception explains."""
    for exception in exceptions:
        if exception.get("rule") not in RULES:
            raise ValueError(f"例外 {exception.get('subject')}：没有这条规则 {exception.get('rule')}")
        if not exception.get("reason", "").strip():
            raise ValueError(f"例外 {exception['rule']} {exception['subject']} 没有写理由")
    still_open, excused, used = [], [], set()
    for finding in findings:
        index = next((i for i, e in enumerate(exceptions)
                      if e["rule"] == finding.rule and fnmatchcase(finding.subject, e["subject"])), None)
        if index is None:
            still_open.append(finding)
        else:
            used.add(index)
            excused.append(Finding(finding.rule, finding.subject, finding.detail, exceptions[index]["reason"]))
    unused = [Finding("unused-exception", f"{e['rule']} {e['subject']}", e["reason"])
              for i, e in enumerate(exceptions) if i not in used]
    return still_open + unused, excused


def audit(root, paths, coverage, exceptions):
    catalogs = [load(root, path) for path in paths]
    records = {reference: record for catalog in catalogs for reference, record in catalog.records.items()}
    guidance = {reference: text for catalog in catalogs for reference, text in catalog.guidance.items()}
    names, latest = defaults_check.tool_names(root), newest(records)
    found = []
    for agent in current_agents(catalogs, records).values():
        capability = records[agent["capability_ref"]]
        found += capability_findings(agent, capability, records, latest)
        found += told_findings(agent, capability, guidance, names, coverage)
        found += text_findings(capability, guidance, latest)
    for catalog in catalogs:
        found += [*binding_findings(catalog, records), *default_findings(catalog, records)]
    findings, excused = excuse(list(dict.fromkeys(found)), exceptions)
    selections = {}
    for catalog in catalogs:
        for role, agent in bindings(catalog).items():
            # Software development binds the platform administrator again, to the same agent.
            selections.setdefault((role, agent), selection(catalog, role, agent, records))
    return Report(list(selections.values()), findings, excused)


def selection_lines(report):
    for chosen in report.selections:
        yield f"{chosen.role} -> {chosen.agent}（{chosen.package}）"
        for label, value in (("能力", [chosen.capability]), ("模型", [chosen.model]), ("Harness", [chosen.harness]),
                             ("工具", chosen.tools), ("技能", chosen.skills), ("Spec", chosen.specs),
                             ("改进目标", chosen.improvement)):
            yield f"    {label}：{'、'.join(value) or '未选择'}"


def finding_lines(report, full):
    """Findings by rule and cause. Most repeat over the 31 combinations of a role, so name three."""
    groups = {}
    for finding in report.findings:
        groups.setdefault((finding.rule, finding.detail), []).append(finding.subject)
    for (rule, detail), subjects in groups.items():
        shown = subjects if full else subjects[:3]
        more = f" 等 {len(subjects)} 个" if len(shown) < len(subjects) else ""
        yield f"  [{rule}] {RULES[rule]}：{'、'.join(shown)}{more}。{detail}"


def main(values=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--json", action="store_true", help="输出完整结果")
    parser.add_argument("--full", action="store_true", help="列出每一个智能体，不合并同类")
    options = parser.parse_args(values)
    try:
        report = audit(ROOT, CATALOGS, json.loads(COVERAGE.read_text()), json.loads(EXCEPTIONS.read_text())["exceptions"])
    except (OSError, KeyError, ValueError) as error:
        raise SystemExit(f"catalog-audit: {error}") from error
    if options.json:
        print(json.dumps(asdict(report), ensure_ascii=False, indent=2))
        return 1 if report.findings else 0
    print(f"catalog-audit: {len(report.selections)} 个默认岗位")
    print("\n".join(selection_lines(report)))
    if report.excused:
        print(f"有理由的例外 {len(report.excused)} 项：")
        print("\n".join(f"  [{e.rule}] {e.subject}：{e.reason}" for e in report.excused))
    print(f"发现 {len(report.findings)} 项问题" + ("：" if report.findings else ""))
    if report.findings:
        print("\n".join(finding_lines(report, options.full)))
    return 1 if report.findings else 0


if __name__ == "__main__":
    sys.exit(main())
