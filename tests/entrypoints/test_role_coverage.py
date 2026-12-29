#!/usr/bin/env python3
"""The role coverage check refuses a combination that misses a role's skills or tools, and the
cascade's --cover repairs exactly those. python3 tests/entrypoints/test_role_coverage.py"""
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def module(path):
    spec = importlib.util.spec_from_file_location(path.stem.replace("-", "_"), path)
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


check = module(ROOT / "scripts/check/check-defaults.py")
cascade = module(ROOT / "scripts/release/catalog-cascade.py")
COVERAGE = {
    "roles": {"d.role-clerk": {"skills": ["d.skill-filing:2"], "tools": ["t-read:3"]}},
    "specialists": {"d.agent-auditor-": {"role": "d.role-clerk", "skills": ["d.skill-audit:1"]}},
}


class RoleCoverage(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.catalog = Path(self.directory.name)
        self.types = {"agent": [], "capability": []}
        for name, revision, skills, tools in (
            ("one", 1, ["d.skill-other:1", "d.skill-filing:2"], ["t-read:3"]),
            ("two", 1, ["d.skill-filing:1", "d.skill-other:1"], ["t-write:1"]),
            ("late", 1, [], []),
            ("late", 2, ["d.skill-filing:2"], ["t-read:3"]),
            ("auditor-one", 1, ["d.skill-audit:1"], []),
        ):
            self.write("capability", f"d.capability-{name}", revision, skills=skills, tools=tools, permission="kept",
                       spec_refs=["d.spec-note:1"])
            if revision == 1:
                self.write("agent", f"d.agent-{name}", 1, role_ref="d.role-clerk:1",
                           capability_ref=f"d.capability-{name}:1")
        (self.catalog / "manifest.json").write_text(json.dumps({"types": self.types}))
        self.defaults = self.catalog / "defaults.json"
        self.defaults.write_text(json.dumps({"agent": "d.agent-two:1", "capability": "d.capability-two:1"}))

    def write(self, kind, identity, revision, **fields):
        name = f"{identity}-v{revision}.json"
        record = {"type": kind, "identity": identity, "revision": revision, "data": {}, **fields}
        (self.catalog / name).write_text(json.dumps(record))
        self.types[kind].append(name)

    def sources(self):
        manifest = json.loads((self.catalog / "manifest.json").read_text())
        return {f"{s['identity']}:{s['revision']}": s for names in manifest["types"].values()
                for s in (json.loads((self.catalog / n).read_text()) for n in names)}

    def problems(self, extra=()):
        try:
            archived = json.loads((self.catalog / "manifest.json").read_text()).get("archived_sources", [])
            check.check_role_coverage([*self.sources().values(), *extra], set(archived), COVERAGE)
        except ValueError as error:
            return str(error)
        return ""

    def test_new_combinations_follow_current_skills_without_raising_admission_minimum(self):
        self.types["skill"] = []
        for revision in (2, 3, 4):
            self.write("skill", "d.skill-filing", revision)
        (self.catalog / "manifest.json").write_text(json.dumps({
            "types": self.types, "archived_sources": ["d.skill-filing:4"],
        }))
        self.assertIn("d.role-clerk needs 3", self.problems())
        cascade.cover(self.catalog, COVERAGE, [self.defaults], False)
        self.assertEqual(self.problems(), "")
        self.assertEqual(COVERAGE["roles"]["d.role-clerk"]["skills"], ["d.skill-filing:2"])
        self.assertIn("d.skill-filing:3", self.sources()["d.capability-one:2"]["skills"])

    def test_cover_repairs_what_the_check_refuses(self):
        before = self.problems()
        self.assertIn("d.agent-two:1 carries d.skill-filing:1", before)
        self.assertIn("d.agent-two:1 carries t-read:-", before)
        self.assertIn("d.agent-late:1", before)
        self.assertNotIn("d.agent-one:", before)
        self.assertNotIn("auditor", before)
        cascade.cover(self.catalog, COVERAGE, [self.defaults], False)
        self.assertEqual(self.problems(), "")
        now = self.sources()
        self.assertEqual(now["d.capability-two:2"]["skills"], ["d.skill-filing:2", "d.skill-other:1"])
        self.assertEqual(now["d.capability-two:2"]["tools"], ["t-write:1", "t-read:3"])
        self.assertEqual(now["d.capability-two:2"]["permission"], "kept")
        self.assertEqual(now["d.capability-two:1"]["skills"], ["d.skill-filing:1", "d.skill-other:1"])
        self.assertEqual(now["d.agent-late:2"]["capability_ref"], "d.capability-late:2")
        self.assertNotIn("d.capability-late:3", now)
        self.assertNotIn("d.agent-one:2", now)
        self.assertNotIn("d.agent-auditor-one:2", now)
        self.assertEqual(json.loads(self.defaults.read_text()),
                         {"agent": "d.agent-two:2", "capability": "d.capability-two:2"})
        size = len(now)
        cascade.cover(self.catalog, COVERAGE, [], False)
        self.assertEqual(len(self.sources()), size)

    def test_every_combination_selects_the_specs_of_what_its_role_delivers(self):
        coverage = {**COVERAGE, "roles": {"d.role-clerk": {
            **COVERAGE["roles"]["d.role-clerk"], "spec_refs": ["d.spec-receipt:2"]}}}
        cascade.cover(self.catalog, COVERAGE, [], False)
        with self.assertRaises(ValueError) as refused:
            check.check_role_coverage([*self.sources().values()], set(), coverage)
        self.assertIn("d.agent-one:1 carries d.spec-receipt:-, d.role-clerk needs 2", str(refused.exception))
        cascade.cover(self.catalog, coverage, [], False)
        self.assertEqual(self.sources()["d.capability-one:2"]["spec_refs"],
                         ["d.spec-note:1", "d.spec-receipt:2"])
        check.check_role_coverage([*self.sources().values()], set(), coverage)
        # A capability without any Spec is refused, also one of a specialist without a rule for it.
        auditor = self.catalog / "d.capability-auditor-one-v1.json"
        auditor.write_text(json.dumps({**json.loads(auditor.read_text()), "spec_refs": []}))
        with self.assertRaises(ValueError) as refused:
            check.check_role_coverage([*self.sources().values()], set(), coverage)
        self.assertIn("d.agent-auditor-one:1 selects no Spec", str(refused.exception))
        self.assertNotIn("d.agent-one", str(refused.exception))

    def test_a_workflow_step_names_only_skills_every_combination_carries(self):
        cascade.cover(self.catalog, COVERAGE, [], False)
        step = {"key": "file", "executor": {"role_ref": "d.role-clerk:1"}, "required_skill_refs": ["d.skill-other:1"]}
        workflow = {"type": "workflow", "identity": "d.workflow", "revision": 1, "data": {"steps": [step]}}
        self.assertIn("d.agent-late lacks ['d.skill-other:1']", self.problems([workflow]))

    def test_a_page_names_only_published_kernel_revisions(self):
        page = self.catalog / "web/src/preset.ts"
        page.parent.mkdir(parents=True)
        page.write_text('bind("builtin-agent-one:1"); open("builtin-devdesk-agent-domain-analyst:1");')
        check.check_page_references(self.catalog, {"builtin-agent-one:1"})
        with self.assertRaises(ValueError) as refused:
            check.check_page_references(self.catalog, {"builtin-agent-one:2"})
        self.assertIn("web/src/preset.ts names builtin-agent-one:1", str(refused.exception))
        self.assertNotIn("analyst", str(refused.exception))

    def test_the_kernel_keeps_what_released_packages_name(self):
        check.check_released_kernel({"builtin-agent-one:1", "builtin-agent-one:2"}, ["builtin-agent-one:1"])
        with self.assertRaises(ValueError) as refused:
            check.check_released_kernel({"builtin-agent-one:2"}, ["builtin-agent-one:1"])
        self.assertIn("builtin-agent-one:1", str(refused.exception))

    def test_a_combination_carries_one_revision_of_each_skill(self):
        cascade.cover(self.catalog, COVERAGE, [], False)
        self.write("capability", "d.capability-one", 2, skills=["d.skill-filing:3", "d.skill-filing:2"], tools=["t-read:3"])
        self.write("agent", "d.agent-one", 2, role_ref="d.role-clerk:1", capability_ref="d.capability-one:2")
        (self.catalog / "manifest.json").write_text(json.dumps({"types": self.types}))
        self.assertIn("d.agent-one:2 carries several revisions of d.skill-filing", self.problems())

    def test_every_workflow_the_package_starts_is_bound(self):
        package = self.catalog / "package"
        for folder in ("catalog", "types", "services/one"):
            (package / folder).mkdir(parents=True)

        def put(name, value):
            (package / name).write_text(json.dumps(value))

        for revision in (1, 2):
            put(f"catalog/flow-v{revision}.json", {"identity": "d.flow", "revision": revision})
        put("catalog/manifest.json", {"types": {"workflow": ["flow-v1.json", "flow-v2.json"]}})
        put("catalog/defaults.json", {"workflow_ref": "d.flow:2"})
        put("domain.json", {"assets": [{"directory": "types", "prefix": "configurations/entity-types"}]})
        put("services/one/service.json", {"operations": {"launch": {"fixed": {"workflow_ref": "d.flow:2", "type_ref": "d.flow:9"}}}})
        put("types/all.json", {"d.matter:1": {"workflows": {"d.flow:1": {}}}, "d.note:1": {}})
        with self.assertRaises(ValueError) as refused:
            check.check_workflow_bindings(package)
        self.assertIn("workflow_ref names d.flow:2", str(refused.exception))
        self.assertIn("services/one/service.json/operations/launch/fixed/workflow_ref names d.flow:2", str(refused.exception))
        self.assertNotIn("d.flow:9", str(refused.exception))
        put("types/all.json", {"d.matter:1": {"workflows": {"d.flow:1": {}, "d.flow:2": {}}}})
        check.check_workflow_bindings(package)

    def test_a_released_workflow_revision_is_never_dropped_from_a_list(self):
        package = self.catalog / "package"
        (package / "services/one").mkdir(parents=True)
        (package / "types").mkdir()

        def put(bound, called):
            (package / "domain.json").write_text(json.dumps(
                {"assets": [{"directory": "types", "prefix": "configurations/entity-types"}]}))
            (package / "types/all.json").write_text(json.dumps(
                {"d.matter:1": {"workflows": {ref: {} for ref in bound}}, "d.note:1": {}}))
            (package / "services/one/service.json").write_text(json.dumps(
                {"id": "d.one", "dependencies": [{"service": "e.advice", "version": 1, "workflows": called}, {"service": "e.plain"}]}))

        both = ["d.flow:1", "d.flow:2"]
        released = {"entity type d.matter:1": both, "d.one calls e.advice": both}
        put(both, both)
        check.check_released_workflows(package, released)
        # The next release replaces the revision a running flow was started with.
        put(both, ["d.flow:2"])
        with self.assertRaises(ValueError) as refused:
            check.check_released_workflows(package, released)
        self.assertIn("d.one calls e.advice no longer names d.flow:1", str(refused.exception))
        # A new revision has to be recorded, or nobody would notice when it goes.
        put(both, both + ["d.flow:3"])
        with self.assertRaises(ValueError) as refused:
            check.check_released_workflows(package, released)
        self.assertIn("d.flow:3: record it", str(refused.exception))


if __name__ == "__main__":
    unittest.main()
