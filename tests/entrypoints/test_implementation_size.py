"""Regressions for the production size denominator and exact behavioral comparisons."""
from copy import deepcopy
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts/quality'))
from implementation_size import check_scope, compare, counted, product, require_same


class SizeContract(unittest.TestCase):
    def test_duplicate_paths_and_single_merged_tree(self):
        source = {'web/src/a.ts': 9}
        raw = {'web/src/a.ts': {'code': 9}, 'web/src/b.ts': {'code': 9}, 'SUM': {'code': 18}}
        merged = counted({'web/src/a.ts', 'web/src/b.ts'}, raw)
        self.assertEqual(compare(source, merged)['eligible_net_reduction'], -9)
        self.assertEqual(compare(source, merged | merged)['code'], 18)
        with self.assertRaisesRegex(ValueError, 'coverage'):
            counted({'web/src/a.ts'}, raw)
        with self.assertRaisesRegex(ValueError, 'coverage'):
            counted(set(merged) | {'missing.ts'}, raw)
        raw['SUM']['code'] = 9
        with self.assertRaisesRegex(ValueError, 'sum'):
            counted(set(merged), raw)

    def test_new_roots_tests_and_excluded_package(self):
        for path in ('crates/a/src/main.rs', 'crates/a/build.rs', 'scripts/rust/catalog_build.rs',
                     'crates/a/src/storage/projection.sql',
                     'scripts/release/assistant_delivery.py',
                     'scripts/release/platform-release.mjs', 'scripts/release/domains.py',
                     'plugins/sample/runtime/task.py', 'plugins/sample/web/entry.tsx',
                     'plugins/sample/services/echo/src/handler.mjs',
                     'plugins/sample/shared/util/src/index.mjs',
                     'extensions/material-document/extension/main.sh', 'sql/init.sql'):
            self.assertTrue(product(Path(path)), path)
        for path in ('tests/entrypoints/check.py', 'crates/a/tests/workflow.rs',
                     'crates/a/tests/fixture.sql',
                     'plugins/sample/services/echo/tests/handler.test.mjs'):
            self.assertFalse(product(Path(path)), path)
        source = Path('web/src/a.ts')
        for name in ('app/a.ts', 'app/unknown.sql', 'scripts/moved.ts', 'scripts/release/unknown.mjs',
                     'backend/new.mts', 'web/src/new.unknown'):
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, 'outside'):
                check_scope({source}, {Path(name)})
        target = Path('tests/a.ts')
        with self.assertRaisesRegex(ValueError, 'moved'):
            check_scope({source}, {target}, [(source, target)])
        retirement = compare({'plugins/ecommerce-outbound/web/src/a.ts': 7}, {})
        self.assertEqual(retirement['eligible_net_reduction'], 0)
        self.assertEqual(retirement['excluded_deletions'], 7)

    def test_runtime_sources_are_counted(self):
        for name in ('scripts/domain/deploy/install.sh', 'scripts/domain/agent_bridge.py',
                     'scripts/release/source-client.mjs', 'crates/adapters/runtime/turn-supervisor.mjs',
                     'permissions/backends/claude/hook.mjs',
                     'scripts/release/runtime-evidence.py'):
            self.assertTrue(product(Path(name)), name)
        check_scope(set(), {Path('sdk/domain/target/template/_gitignore')})

    def test_workflow_scripts_are_ci_tooling(self):
        script = Path('.github/scripts/runner-retry.cjs')
        self.assertFalse(product(script))
        check_scope(set(), {script})
        for name in ('.github/scripts/app.ts', '.github/app.cjs', '.github/actions/scripts/app.cjs'):
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, 'outside'):
                check_scope(set(), {Path(name)})

    def test_behavior_comparison_rejects_unapproved_differences(self):
        before = {'failure': 'stale_revision', 'signers': ['reviewer'], 'effects': ['publish'],
                  'recovered': {'revision': 2, 'step': 'waiting_confirmation'}}
        require_same(before, deepcopy(before))
        for key, change in [('failure', 'not_found'), ('signers', []),
                            ('effects', ['publish', 'publish']), ('recovered', None)]:
            with self.subTest(key=key):
                after = deepcopy(before)
                after[key] = change
                with self.assertRaisesRegex(ValueError, key):
                    require_same(before, after)
        with self.assertRaisesRegex(ValueError, 'revision'):
            require_same({'revision': 1}, {'revision': True})


if __name__ == '__main__':
    unittest.main()
