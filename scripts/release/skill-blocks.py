#!/usr/bin/env python3
"""Keep text that several skills share, and the acceptance rules each role answers for, in one
source each.

    python3 scripts/release/skill-blocks.py --write    regenerate the blocks
    python3 scripts/release/skill-blocks.py --check    fail when a block is stale or a rule has no reader

A skill marks where a block goes; only the newest revision of a skill is regenerated:

    <!-- shared:NAME [groups] -->
    <!-- /shared:NAME -->

NAME is a file of scripts/release/skill-text/, or one of
- rules            the rules whose output this skill's role produces, with a self-check line
- rules-checked    the ids and titles of the named groups (`delivery design platform`)
- platform-ranges  how many files one call of each platform operation takes

The rules come from schemas/service-acceptance-rules.json. A rule names the step that answers
for it; the default workflows say which role runs that step. Steps run by a tool, by the pilot
or by the platform leave the manager to act on a refusal, so the manager holds their rules.
"""
import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TEAMS = {"接入": "domain-onboarding", "研发": "software-development"}
OUTSIDE = {"平台", "试点人员"}
REVIEWER = "独立评审岗"
BLOCK = re.compile(r"<!-- shared:([a-z-]+)((?: [a-z]+)*) -->\n(.*?)<!-- /shared:\1 -->", re.S)
CHECK = "提交前自检"
ACT = "派发、重试或退回前自检"


class Package:
    """The newest revision of every record of one package."""

    def __init__(self, root, name):
        self.name, self.catalog = name, root / "plugins" / name / "catalog"
        manifest = json.loads((self.catalog / "manifest.json").read_text())
        self.defaults = json.loads((self.catalog / manifest["defaults"]).read_text())
        self.latest = {}
        for relative in (f for files in manifest["types"].values() if isinstance(files, list) for f in files):
            path = self.catalog / relative
            record = json.loads(path.read_text())
            if "identity" in record and record["revision"] > self.latest.get(record["identity"], (0,))[0]:
                self.latest[record["identity"]] = (record["revision"], path, record)

    def skills(self):
        """identity -> (path of the text, text), for the newest revision of each skill."""
        found = {}
        for identity, (_, path, record) in self.latest.items():
            if record["type"] == "skill":
                attached = record["data"].get("body_file")
                found[identity] = ((path.parent / attached, (path.parent / attached).read_text()) if attached
                                   else (path, record["data"].get("body", "")))
        return found

    def steps(self):
        """step key -> the roles that run it; None stands for a tool."""
        found = {}

        def walk(value):
            if isinstance(value, dict):
                executor = value.get("executor")
                if "key" in value and isinstance(executor, dict):
                    if executor.get("role_ref"):
                        found.setdefault(value["key"], set()).add(identity_of(executor["role_ref"]))
                    elif executor.get("tool_ref"):
                        found.setdefault(value["key"], set()).add(None)
                for child in value.values():
                    walk(child)
            elif isinstance(value, list):
                for child in value:
                    walk(child)

        for field in ("workflow_ref", "task_workflow_ref"):
            if reference := self.defaults.get(field):
                walk(self.latest[identity_of(reference)][2]["data"])
        return found

    @property
    def manager(self):
        return identity_of(self.defaults["orchestrator_role_ref"])


def identity_of(reference):
    return reference.rpartition(":")[0]


def load(root):
    registry = json.loads((root / "schemas/service-acceptance-rules.json").read_text())
    coverage = json.loads((root / "scripts/check/role-coverage.json").read_text())["roles"]
    return registry, coverage, {name: Package(root, name) for name in TEAMS.values()}


def owners(rule, packages, coverage):
    """The roles that act on this rule."""
    stated = rule["owner"].split("，")[0]
    if stated == REVIEWER:
        return {role for role in coverage if re.split(r"[.-]", role)[-1] == "reviewer"}
    parts, team, roles = stated.split("、"), None, set()
    for part in parts:
        words = part.split()
        if words[0] in TEAMS:
            team = packages[TEAMS[words.pop(0)]]
        elif part in OUTSIDE:
            roles.add(packages["domain-onboarding"].manager)
            continue
        known = team.steps() if team else {}
        if len(words) != 1 or words[0] not in known:
            raise ValueError(f"{rule['id']}: no default workflow has the step its owner names: {rule['owner']}")
        roles |= {role or team.manager for role in known[words[0]]}
    return roles


def by_role(registry, packages, coverage):
    found = {}
    for rule in registry["rules"]:
        for role in sorted(owners(rule, packages, coverage)):
            found.setdefault(role, []).append(rule)
    return found


def rule_table(rules, manager):
    ids = "、".join(rule["id"] for rule in rules)
    line = (f"{ACT} {ids}：先按上表确认是谁的问题，再动作。" if manager
            else f"{CHECK} {ids}：逐条确认满足，有一条不满足就先改正，不提交。")
    rows = [f"| {r['id']} | {r['title']} | {r['field']} | {r['reason']} | {r['fix']} |" for r in rules]
    return "\n".join(["| 编号 | 规则 | 字段 | 不通过的情形 | 怎样做到 |", "|---|---|---|---|---|", *rows, "", line])


def ranges(registry):
    groups = {}
    for name, operation in registry["platform_operations"].items():
        low, high = operation["files_per_call"]["min"], operation["files_per_call"]["max"]
        text = f"不少于 {low}，没有上限" if high is None else str(low) if low == high else f"{low}–{high}"
        groups.setdefault(text, []).append(f"`{name}`")
    return "单次文件数：" + "；".join(f"{'、'.join(names)} {text}" for text, names in groups.items()) + "。"


def render(name, groups, skill, context):
    registry, texts, role_of, rules, managers = context
    if name == "rules":
        role = role_of.get(skill)
        if not rules.get(role):
            raise ValueError(f"{skill}: its role answers for no rule")
        return rule_table(rules[role], role in managers)
    if name == "rules-checked":
        known = {rule["group"] for rule in registry["rules"]}
        if not groups or set(groups) - known:
            raise ValueError(f"{skill}: rules-checked names the groups it lists, one of {sorted(known)}")
        return "、".join(f"{r['id']} {r['title']}" for r in registry["rules"] if r["group"] in groups) + "。"
    if name == "platform-ranges":
        return ranges(registry)
    if name not in texts:
        raise ValueError(f"{skill}: there is no shared text {name}")
    return texts[name]


def regenerate(root):
    """[(path, stored text, text with current blocks, skill)] and what the rules lack."""
    registry, coverage, packages = load(root)
    texts = {p.stem: p.read_text().strip() for p in sorted((root / "scripts/release/skill-text").glob("*.md"))}
    skills = {i: value for package in packages.values() for i, value in package.skills().items()}
    # A skill two roles carry has no single producer; such a skill may not hold a rule table.
    carriers = {}
    for role, required in coverage.items():
        for reference in required.get("skills", []):
            carriers.setdefault(identity_of(reference), []).append(role)
    role_of = {skill: roles[0] for skill, roles in carriers.items() if len(roles) == 1}
    rules = by_role(registry, packages, coverage)
    context = (registry, texts, role_of, rules, {p.manager for p in packages.values()})
    changes, current = [], {}
    for skill, (path, text) in sorted(skills.items()):
        if text.count("<!-- shared:") != len(BLOCK.findall(text)):
            raise ValueError(f"{skill}: a shared block is not closed by its own marker")
        fresh = BLOCK.sub(lambda m: f"<!-- shared:{m[1]}{m[2]} -->\n{render(m[1], m[2].split(), skill, context)}\n"
                                    f"<!-- /shared:{m[1]} -->", text)
        current[skill] = fresh
        if fresh != text:
            changes.append((path, text, fresh, skill))
    return changes, unread(rules, coverage, current)


def unread(rules, coverage, skills):
    """Rules missing from the table or the self-check line of the skills their role must carry."""
    problems = []
    for role, owned in rules.items():
        blocks = [body for reference in coverage[role]["skills"]
                  for name, _, body in BLOCK.findall(skills.get(identity_of(reference), "")) if name == "rules"]
        for rule in owned:
            told = [b for b in blocks if f"| {rule['id']} |" in b]
            checked = [line for b in blocks for line in b.splitlines()
                       if line.startswith((CHECK, ACT)) and re.search(rf"{rule['id']}(?!\d)", line)]
            if not told or not checked:
                problems.append(f"{rule['id']} {rule['title']}: no skill of {role} "
                                f"{'states it' if not told else 'asks to check it before delivering'}")
    return problems


def write(path, old, new):
    if path.suffix == ".md":
        path.write_text(new)
        return
    record = json.loads(path.read_text())
    record["data"]["body"] = new
    path.write_text(json.dumps(record, ensure_ascii=False, indent=2) + "\n")


def check(root=ROOT):
    changes, problems = regenerate(root)
    problems = [f"{skill}: shared text is stale, run skill-blocks.py --write" for *_, skill in changes] + problems
    if problems:
        raise ValueError("shared skill text:\n  " + "\n  ".join(problems))
    print("check-defaults: every acceptance rule is in the skill and the self-check of the role that answers for it")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    try:
        if args.write:
            for path, old, new, skill in regenerate(ROOT)[0]:
                write(path, old, new)
                print(f"wrote {skill}")
        check()
    except ValueError as error:
        raise SystemExit(f"skill-blocks: {error}") from error
    return 0


if __name__ == "__main__":
    sys.exit(main())
