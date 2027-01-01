#!/usr/bin/env python3
"""Pruning a package catalog keeps what the package still names, and only that.
python3 tests/entrypoints/test_catalog_prune.py"""
import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("catalog_prune", ROOT / "scripts/release/catalog-prune.py")
prune = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prune)


class CatalogPrune(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.package = Path(directory.name) / "package"
        self.types = {}
        self.released = Path(directory.name) / "released.json"
        self.write(self.released, {"packages": {"d": {"entity type": ["d.flow:2"]}}})
        for revision in (1, 2, 3, 4):
            self.record("workflow", "d.flow", revision, uses=[f"d.skill:{revision}"])
            self.record("skill", "d.skill", revision, body=f"Hand over as `d.spec:{revision}` says.\n")
            self.record("spec", "d.spec", revision)
        self.record("agent", "d.agent", 1, uses=["d.skill:4"])
        self.record("agent", "d.agent", 2, uses=["d.skill:4"])
        self.write(self.package / "services/intake/service.json", {"workflows": ["d.flow:1"]})
        self.write(self.package / "domain.json", {"id": "d"})
        self.write(self.package / "catalog/defaults.json", {"workflow": "d.flow:4"})
        self.write(self.package / "catalog/manifest.json", {"schema_version": 1, "types": self.types})

    @staticmethod
    def write(path, value):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(value))

    def record(self, kind, identity, revision, uses=(), body=None):
        name = f"{kind}/{identity}-v{revision}.json"
        data = {"uses": list(uses)}
        if body:
            data["body_file"] = f"{identity}-v{revision}.md"
            path = self.package / f"catalog/{kind}/{data['body_file']}"
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(body)
        self.types.setdefault(kind, []).append(name)
        self.write(
            self.package / "catalog" / name, {"type": kind, "identity": identity, "revision": revision, "data": data}
        )

    def test_only_superseded_records_nothing_names_go(self):
        manifest, delete, gone, kept = prune.plan(self.package, self.released)
        # Revision 1 is bound by a service and 2 is a released workflow. Each keeps what it uses,
        # also what only the text of its skill names.
        for kind in ("workflow", "skill", "spec"):
            self.assertEqual([n[-7:-5] for n in manifest["types"][kind]], ["v1", "v2", "v4"])
        self.assertEqual(manifest["types"]["agent"], ["agent/d.agent-v2.json"])
        self.assertEqual(
            sorted(str(p.relative_to(self.package / "catalog")) for p in delete),
            [
                "agent/d.agent-v1.json",
                "skill/d.skill-v3.json",
                "skill/d.skill-v3.md",
                "spec/d.spec-v3.json",
                "workflow/d.flow-v3.json",
            ],
        )
        self.assertEqual((sum(gone.values()), kept), (4, 10))

    def test_a_shared_body_stays_with_the_record_that_still_uses_it(self):
        old, new = (self.package / f"catalog/skill/d.skill-v{n}.json" for n in (3, 4))
        record = json.loads(new.read_text())
        record["data"]["body_file"] = json.loads(old.read_text())["data"]["body_file"]
        self.write(new, record)
        deleted = {p.name for p in prune.plan(self.package, self.released)[1]}
        self.assertIn("d.skill-v3.json", deleted)
        self.assertNotIn("d.skill-v3.md", deleted)

    def test_nothing_is_left_to_remove_from_the_built_in_packages(self):
        for name in ("software-development", "domain-onboarding"):
            with self.subTest(package=name):
                gone = prune.plan(ROOT / "plugins" / name)[2]
                self.assertEqual(
                    sum(gone.values()), 0, f"{name}: run scripts/release/catalog-prune.py plugins/{name}"
                )


if __name__ == "__main__":
    unittest.main()
