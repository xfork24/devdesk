#!/usr/bin/env python3
"""The catalog audit names a default that is selected wrongly or not at all, and accepts an exception
only with its reason. python3 tests/entrypoints/test_catalog_audit.py"""
import contextlib
import importlib.util
import io
import json
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("catalog_audit", ROOT / "scripts/check/catalog-audit.py")
audit = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(audit)
COVERAGE = {"roles": {"d.role": {}}, "specialists": {"d.agent-audit-": {"not_its_call": ["clock.read"]}}}


class CatalogAudit(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.kernel = [
            self.record("harness", "h-pi", 1, provider="pi"),
            self.record("harness", "h-dsh", 1, provider="dsh"),
            self.record("model", "m-flash", 1),
            self.tool("t-pi", 1, "pi.native", "harness.native", "pi"),
            self.tool("t-dsh", 1, "dsh.native", "harness.native", "dsh"),
            self.tool("t-codex", 1, "harness.native", "harness.native"),
            self.tool("t-lint", 2, "spec.lint"),
            self.tool("t-lint", 3, "spec.lint"),
            self.tool("t-clock", 1, "clock.read"),
        ]
        self.capability = self.record("capability", "d.cap", 1, refs={
            "role_refs": ["d.role:1"], "model_ref": "m-flash:1", "harness_ref": "h-pi:1", "skills": ["d.skill:1"],
            "spec_refs": ["d.spec:1"], "tools": ["t-pi:1", "t-lint:3"]}, improvement={"targets": ["skill"]})
        self.package = [
            self.record("role", "d.role", 1),
            self.record("spec", "d.spec", 1),
            self.record("skill", "d.skill", 1, body="交稿前用 spec.lint 检查"),
            self.capability,
            self.record("agent", "d.agent", 1, refs={"role_ref": "d.role:1", "capability_ref": "d.cap:1"}),
        ]
        self.kernel_defaults = {"tool_selections": {"lint": ["t-lint:3"]}}
        self.defaults = {"role_agent_bindings": {"d.role:1": "d.agent:1"}}

    @staticmethod
    def record(kind, identity, revision, refs=None, **data):
        return {"type": kind, "identity": identity, "revision": revision, "name": identity, **(refs or {}), "data": data}

    def tool(self, identity, revision, name, implementation="platform", provider=None):
        data = {"qualified_name": name, "implementation": implementation}
        return self.record("tool", identity, revision, **(data | ({"harness_provider": provider} if provider else {})))

    def write(self, directory, records, defaults, archived=()):
        types = {}
        for record in records:
            name = f"{record['type']}s/{record['identity']}-v{record['revision']}.json"
            (directory / name).parent.mkdir(parents=True, exist_ok=True)
            (directory / name).write_text(json.dumps(record))
            types.setdefault(record["type"], []).append(name)
        (directory / "defaults.json").write_text(json.dumps(defaults))
        (directory / "manifest.json").write_text(json.dumps(
            {"types": types, "defaults": "defaults.json", "archived_sources": list(archived)}))

    def problems(self, exceptions=(), archived=()):
        self.write(self.root / "kernel/core", self.kernel, self.kernel_defaults)
        self.write(self.root / "plugins/d/catalog", self.package, self.defaults, archived)
        self.report = audit.audit(self.root, ["kernel/core", "plugins/d/catalog"], COVERAGE, list(exceptions))
        return {(finding.rule, finding.subject) for finding in self.report.findings}

    def test_a_complete_selection_has_no_finding_and_is_listed_whole(self):
        self.assertEqual(self.problems(), set())
        text = "\n".join(audit.selection_lines(self.report))
        for part in ("d.role:1", "d.agent:1", "m-flash:1", "h-pi:1", "t-lint:3", "d.skill:1", "d.spec:1", "skill"):
            self.assertIn(part, text)

    def test_a_capability_without_spec(self):
        self.capability["spec_refs"] = []
        self.assertEqual(self.problems(), {("missing-spec", "d.agent")})
        del self.capability["spec_refs"]
        self.assertEqual(self.problems(), {("missing-spec", "d.agent")})

    def test_an_outdated_tool_of_a_current_agent_only(self):
        self.capability["tools"] = ["t-pi:1", "t-lint:2"]
        self.assertEqual(self.problems(), {("outdated-tool", "d.agent t-lint:2")})
        # A newer revision holds the current tool. While the default binds the old one, new runs still use it.
        self.package += [
            {**self.capability, "revision": 2, "tools": ["t-pi:1", "t-lint:3"]},
            self.record("agent", "d.agent", 2, refs={"role_ref": "d.role:1", "capability_ref": "d.cap:2"})]
        self.assertEqual(self.problems(), {("outdated-binding", "d.role:1"), ("outdated-tool", "d.agent t-lint:2")})
        self.defaults["role_agent_bindings"]["d.role:1"] = "d.agent:2"
        self.assertEqual(self.problems(), set())

    def test_native_tools_of_another_harness(self):
        self.capability["harness_ref"] = "h-dsh:1"
        self.assertEqual(self.problems(), {("native-tool", "d.agent t-pi:1")})
        # A native group that names no provider belongs to Codex, as the domain crate reads it.
        self.capability["tools"] = ["t-dsh:1", "t-codex:1", "t-lint:3"]
        self.assertEqual(self.problems(), {("native-tool", "d.agent t-codex:1")})

    def test_a_default_tool_the_catalog_does_not_publish(self):
        self.kernel_defaults["tool_selections"]["lint"] = ["t-lint:1", "t-lint:3"]
        self.assertEqual(self.problems(), {("missing-default-tool", "lint t-lint:1")})

    def test_the_package_default_capability_against_the_role_binding(self):
        self.package.append({**self.capability, "identity": "d.cap-dsh", "harness_ref": "h-dsh:1", "tools": ["t-lint:3"]})
        self.defaults |= {"capability_ref": "d.cap-dsh:1", "harness_ref": "h-dsh:1"}
        self.assertEqual(self.problems(), {("default-capability", "d.cap-dsh")})
        self.defaults["harness_ref"] = "h-pi:1"
        self.assertEqual(self.problems(), {("default-capability", "d.cap-dsh"), ("default-trio", "d.cap-dsh harness_ref")})
        # Most capabilities name no role; the agent that carries one does.
        del self.package[-1]["role_refs"]
        self.assertNotIn(("default-capability", "d.cap-dsh"), self.problems())
        self.package.append(self.record("agent", "d.agent-dsh", 1, refs={"role_ref": "d.role:1", "capability_ref": "d.cap-dsh:1"}))
        self.assertIn(("default-capability", "d.cap-dsh"), self.problems())

    def test_a_binding_to_an_agent_of_another_role(self):
        self.package.append(self.record("role", "d.other", 1))
        self.defaults["role_agent_bindings"]["d.other:1"] = "d.agent:1"
        self.assertEqual(self.problems(), {("binding-role", "d.other:1")})

    def test_a_skill_that_names_a_tool_the_capability_lacks(self):
        self.capability["tools"] = ["t-pi:1"]
        self.assertEqual(self.problems(), {("skill-tool", "d.agent spec.lint")})

    def test_a_skill_that_names_a_replaced_revision(self):
        self.package.append(self.record("delivery_type", "d.outline", 8))
        self.package[2] = self.record("skill", "d.skill", 1, body="校验 `d.outline:8`，再用 spec.lint")
        self.assertEqual(self.problems(), set())
        self.package[2] = self.record("skill", "d.skill", 1, body="校验 `d.outline:7`，再用 spec.lint")
        self.assertEqual(self.problems(), {("outdated-text", "d.skill:1 d.outline:7")})

    def test_a_skill_in_its_own_file_and_a_tool_only_another_role_calls(self):
        self.package[2] = self.record("skill", "d.skill", 1, body_file="skill.md")
        self.package[4] = self.record("agent", "d.agent-audit-one", 1, refs={"role_ref": "d.role:1", "capability_ref": "d.cap:1"})
        self.defaults["role_agent_bindings"]["d.role:1"] = "d.agent-audit-one:1"
        body = self.root / "plugins/d/catalog/skills/skill.md"
        body.parent.mkdir(parents=True)
        body.write_text("记录员调用 clock.read，你调用 spec.lint")
        self.assertEqual(self.problems(), set())

    def test_an_exception_needs_a_reason_and_something_to_excuse(self):
        self.capability["spec_refs"] = []
        excused = {"rule": "missing-spec", "subject": "d.agent*", "reason": "规范由步骤指定"}
        self.assertEqual(self.problems([excused]), set())
        self.assertEqual([e.reason for e in self.report.excused], ["规范由步骤指定"])
        with self.assertRaisesRegex(ValueError, "理由"):
            self.problems([{**excused, "reason": " "}])
        with self.assertRaisesRegex(ValueError, "没有这条规则"):
            self.problems([{**excused, "rule": "missing-specs"}])
        # An excuse nothing needs any more would hide the next problem of that name.
        self.capability["spec_refs"] = ["d.spec:1"]
        self.assertEqual(self.problems([excused]), {("unused-exception", "missing-spec d.agent*")})

    def test_archived_records_guide_no_new_run(self):
        self.package += [{**self.capability, "identity": "d.cap-old", "spec_refs": []},
                         self.record("agent", "d.agent-old", 1, refs={"role_ref": "d.role:1", "capability_ref": "d.cap-old:1"})]
        self.assertEqual(self.problems(archived=["d.agent-old:1"]), set())

    def test_the_repository_is_audited_whole(self):
        coverage = json.loads(audit.COVERAGE.read_text())
        report = audit.audit(ROOT, audit.CATALOGS, coverage, json.loads(audit.EXCEPTIONS.read_text())["exceptions"])
        bound = {(role, agent) for path in audit.CATALOGS
                 for role, agent in json.loads((ROOT / path / "defaults.json").read_text()).get("role_agent_bindings", {}).items()}
        self.assertEqual({(s.role, s.agent) for s in report.selections}, bound)
        self.assertFalse([f for f in report.findings if f.rule in ("unused-exception", "missing-default-tool")])
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            code = audit.main([])
        self.assertEqual(code, 1 if report.findings else 0)
        self.assertIn(f"{len(bound)} 个默认岗位", output.getvalue())


if __name__ == "__main__":
    unittest.main()
