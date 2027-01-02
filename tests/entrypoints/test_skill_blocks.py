#!/usr/bin/env python3
"""Shared skill text and rule tables come from one source, every rule reaches the role that
answers for it, and plan skeletons follow the default workflow.
python3 tests/entrypoints/test_skill_blocks.py"""
import importlib.util
import json
import re
import shutil
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RULES = "schemas/service-acceptance-rules.json"
ONBOARDING = "plugins/domain-onboarding/catalog"
SOFTWARE = "plugins/software-development/catalog"


def module(relative):
    path = ROOT / relative
    spec = importlib.util.spec_from_file_location(path.stem.replace("-", "_"), path)
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


blocks = module("scripts/release/skill-blocks.py")
skeletons = module("scripts/check/plan-skeletons.py")


class SkillBlocks(unittest.TestCase):
    """Each case edits its own copy of the shipped catalogs, without their agent matrix."""

    @classmethod
    def setUpClass(cls):
        directory = tempfile.TemporaryDirectory()
        cls.addClassCleanup(directory.cleanup)
        cls.shipped = Path(directory.name)
        matrix = shutil.ignore_patterns("agent", "agents", "capability", "capabilities")
        for folder in (ONBOARDING, SOFTWARE, "plugins/software-development/runtime", "kernel/core",
                       "kernel/engineering", "scripts/release/skill-text"):
            shutil.copytree(ROOT / folder, cls.shipped / folder, ignore=matrix)
        for file in (RULES, "scripts/check/role-coverage.json"):
            (cls.shipped / file).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(ROOT / file, cls.shipped / file)
        for manifest in cls.shipped.rglob("manifest.json"):
            value = json.loads(manifest.read_text())
            value["types"] = {k: v for k, v in value["types"].items() if k not in ("agent", "capability")}
            manifest.write_text(json.dumps(value))

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name) / "repository"
        shutil.copytree(self.shipped, self.root)

    def refused(self, call):
        with self.assertRaises(ValueError) as error:
            call()
        return str(error.exception)

    def skill(self, identity):
        return blocks.Package(self.root, "domain-onboarding").skills()[identity]

    def edit_skill(self, identity, old, new):
        path, text = self.skill(identity)
        self.assertIn(old, text)
        blocks.write(path, text, text.replace(old, new))

    def add_rule(self, **changed):
        path = self.root / RULES
        registry = json.loads(path.read_text())
        registry["rules"].append({**registry["rules"][11], "id": "S99", "title": "新规则", **changed})
        path.write_text(json.dumps(registry, ensure_ascii=False))

    def write(self):
        for path, old, new, _ in blocks.regenerate(self.root)[0]:
            blocks.write(path, old, new)

    def test_the_shipped_skills_are_current(self):
        blocks.check(self.root)
        for package in ("domain-onboarding", "software-development"):
            skeletons.check(self.root, package)

    def test_a_new_rule_reaches_its_producer_through_the_write_mode(self):
        self.add_rule(owner="接入 outline")
        self.assertIn("skill.architect: shared text is stale", self.refused(lambda: blocks.check(self.root)))
        self.write()
        blocks.check(self.root)
        self.assertIn("| S99 | 新规则 |", self.skill("domain-onboarding.skill.architect")[1])
        self.assertNotIn("S99", self.skill("domain-onboarding.skill.tester")[1])

    def test_a_tool_step_leaves_its_rule_to_the_manager(self):
        self.add_rule(owner="接入 build")
        self.write()
        self.assertIn("| S99 |", self.skill("domain-onboarding.skill.coordinator")[1])

    def test_an_owner_no_workflow_knows_is_refused(self):
        self.add_rule(owner="接入 nowhere")
        self.assertIn("S99", self.refused(lambda: blocks.check(self.root)))

    def test_a_skill_without_its_rules_or_self_check_is_refused(self):
        path, text = self.skill("domain-onboarding.skill.engineer")
        begin, end = text.index("<!-- shared:rules -->"), text.index("<!-- /shared:rules -->")
        blocks.write(path, text, text[:begin] + text[end + len("<!-- /shared:rules -->"):])
        self.assertIn("E3 留验达到质量政策: no skill of domain-onboarding.role.engineer states it",
                      self.refused(lambda: blocks.check(self.root)))
        untold = {"domain-onboarding.skill.engineer": "<!-- shared:rules -->\n| E3 | x |\n<!-- /shared:rules -->"}
        coverage = json.loads((self.root / "scripts/check/role-coverage.json").read_text())["roles"]
        rule = {"id": "E3", "title": "x"}
        self.assertIn("asks to check it", blocks.unread({"domain-onboarding.role.engineer": [rule]}, coverage, untold)[0])

    def test_hand_edited_shared_text_is_refused(self):
        self.edit_skill("domain-onboarding.skill.analyst", "合计 64 MiB", "合计 1 MiB")
        self.assertIn("skill.analyst: shared text is stale", self.refused(lambda: blocks.check(self.root)))

    def outdate(self, skill, spec):
        """Name another revision than the current one, and return both references."""
        current = re.search(re.escape(spec) + r":(\d+)", self.skill(skill)[1])
        outdated = f"{spec}:{int(current[1]) + 90}"
        self.edit_skill(skill, current[0], outdated)
        return current[0], outdated

    def test_the_prd_its_review_and_the_acceptance_judge_merge_conditions_by_one_rule(self):
        """Evidence that exists only after delivery never blocks a merge, and neither does a
        requirement the implementing side added by itself."""
        text = (ROOT / "scripts/release/skill-text/delivery-basis.md").read_text().strip()
        package = blocks.Package(ROOT, "software-development")
        skills = package.skills()
        for skill in ("requirements-analysis", "independent-review", "product-acceptance",
                      "domain-package-authoring", "software-design", "task-planning",
                      "release-verification"):
            self.assertIn(text, skills[f"software-development.skill-{skill}"][1], skill)
        workflow = package.latest[blocks.identity_of(package.defaults["workflow_ref"])][2]
        steps = {step["key"]: step for phase in workflow["data"]["steps"]
                 for step in phase["executor"]["operations"]}

        def spec(reference):
            identity, _, revision = reference.rpartition(":")
            held, path, record = package.latest[identity]
            self.assertEqual(held, int(revision), reference)
            body = record["data"].get("body") or (path.parent / record["data"]["body_file"]).read_text()
            return body, {check["key"]: check["instructions"] for check in record["data"]["checks"]}

        for step in ("requirements", "requirements_review"):
            body, checks = spec(next(r for r in steps[step]["spec_refs"] if "stage-prd" in r))
            self.assertIn("## 试装验收项", body)
            self.assertIn("试装验收项", checks["check-merge-conditions"])
            self.assertIn("自加要求", checks["check-merge-conditions"])
        body, checks = spec(next(r for r in steps["product_acceptance"]["spec_refs"] if "opinion" in r))
        self.assertIn("试装验收项", checks["acceptance-evidence"])

    def test_a_hold_names_a_step_before_the_merge_that_can_supply_what_is_missing(self):
        """A merge was once held for the signed package and the finished-request page, which
        exist only after it, so no step of the workflow could ever lift the hold."""
        from jsonschema import Draft202012Validator
        package = blocks.Package(ROOT, "software-development")
        workflow = package.latest[blocks.identity_of(package.defaults["workflow_ref"])][2]
        step = next(step for phase in workflow["data"]["steps"]
                    for step in phase["executor"]["operations"] if step["key"] == "product_acceptance")
        identity, _, revision = step["outputs"]["result"]["delivery_ref"].rpartition(":")
        held, _, record = package.latest[identity]
        self.assertEqual(held, int(revision))
        schema = record["data"]["content_schema"]
        Draft202012Validator.check_schema(schema)
        accepts = Draft202012Validator(schema).is_valid
        opinion = {"recommendation": "hold", "summary": "缺受管归档和办结历史页的凭据", "evidence": [], "open_issues": []}
        missing = {"item": "AC-B7", "missing": "候选上没有停用后的对照测试",
                   "source": "automated_test", "step": "implementation"}
        self.assertFalse(accepts(opinion), "a hold without reasons")
        self.assertFalse(accepts({**opinion, "blocking": []}))
        for later in ("managed_package", "finished_requests", "production"):
            self.assertFalse(accepts({**opinion, "blocking": [{**missing, "source": later}]}), later)
        self.assertFalse(accepts({**opinion, "blocking": [{**missing, "step": " "}]}))
        self.assertTrue(accepts({**opinion, "blocking": [missing]}))
        passed = {**opinion, "recommendation": "needs_attention", "open_issues": ["AC-B7 由操作员上线后取证"]}
        self.assertTrue(accepts(passed))
        self.assertFalse(accepts({**passed, "blocking": [missing]}), "an opinion to merge cannot block")

    def test_an_outdated_skeleton_or_reference_is_refused(self):
        check = lambda: skeletons.check(self.root, "domain-onboarding")  # noqa: E731
        current, outdated = self.outdate("domain-onboarding.skill.coordinator", "domain-onboarding.trial_acceptance")
        said = self.refused(check)
        self.assertIn(f"skeleton node acceptance has delivery_ref {outdated}, the default workflow has {current}", said)
        self.edit_skill("domain-onboarding.skill.coordinator", outdated, current)
        _, outdated = self.outdate("domain-onboarding.skill.reviewer", "domain-onboarding.onboarding_outline")
        self.assertIn(f"skill.reviewer names {outdated}", self.refused(check))


if __name__ == "__main__":
    unittest.main()
