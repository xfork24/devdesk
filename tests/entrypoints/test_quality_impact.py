"""Check production and public-entry ownership, selection closure and fallback."""
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts/quality'))
from impact import MODULES, PLAN, RPC, STEPS, lookup, module_inventory, owner, selection


class Ownership(unittest.TestCase):
    def test_inventory_and_unknown_capability(self):
        index = module_inventory()
        self.assertEqual(index['violations'], [])
        self.assertEqual(index['owned_file_count'], index['tracked_input_file_count'])
        self.assertEqual(index['owned_rpc'], len(RPC))
        for key, name in index['files'].items():
            self.assertEqual(list(lookup(key)), [name])
        for key in RPC:
            self.assertIn('access', lookup(key)[owner(key)]['contract'])
        bad = dict(rpc=list(RPC), platform_handlers=['new.unregistered'], extensions=[], core_inputs=[])
        self.assertIn('unowned public entry: new.unregistered', module_inventory(bad)['violations'])

    def test_named_regressions_are_exercised_by_the_actual_filters(self):
        for method, expected in (
                ('workflow.execution.reconcile', {'rust-orchestration', 'rust-drivers', 'browser-recovery'}),
                ('git.candidate', {'rust-export', 'rust-engineering-candidate'}),
                ('L2-SOFTWARE-POLICY', {'rust-exceptions', 'engineering-evidence', 'node-delivery',
                                         'rust-engineering-candidate', 'docker-delivery', 'browser-delivery'})):
            self.assertTrue(expected <= selection([method])['checks'].keys())
        for step in STEPS.values():
            if step.get('required_names'):
                args = step['command']
                if '--' not in args:
                    # All tests in each explicit integration-test binary run.
                    package = args[args.index('-p') + 1].removeprefix('devdesk-')
                    directory = Path(__file__).resolve().parents[2] / 'crates' / package / 'tests'
                    targets = [directory / f'{args[i + 1]}.rs'
                               for i, flag in enumerate(args) if flag == '--test']
                    for test in step['required_names']:
                        self.assertTrue(any(f'fn {test}(' in path.read_text() for path in targets), test)
                    continue
                filters = args[args.index('--') + 1:]
                for test in step['required_names']:
                    self.assertTrue(any(pattern in test for pattern in filters), test)

    def test_shared_and_missing_paths_are_conservative(self):
        for path in ('unknown.extension', 'crates/host/src/not-yet-known.rs', 'query.workflow_typo',
                     'crates/spi/src/lib.rs', 'permission.binding.preflight', 'domain.entity.put',
                     'crates/adapters/src/storage', 'web/src/sdk'):
            with self.subTest(path=path):
                impact = selection([path])
                self.assertTrue(impact['full_suite_reasons'])
                self.assertEqual(set(impact['checks']), set(STEPS))
        with patch.dict(PLAN['scenarios']['archive'], checks=['typo']):
            self.assertIn('invalid scenario archive', module_inventory()['violations'])

    def test_layer_selection_and_prerequisite_order(self):
        for key, name, check in (
                ('workflow.execution.reconcile', 'L0-WORKFLOW', 'rust-orchestration'),
                ('tests.project', 'L1-TEST', 'docker-delivery'),
                ('plugins/software-development/web/src/workflow/manager/WorkflowController.tsx',
                 'L2-SOFTWARE-UI', 'browser-recovery')):
            with self.subTest(key=key):
                result = selection([key])
                self.assertEqual(result['owners'], {key: name})
                self.assertFalse(result['full_suite_reasons'])
                self.assertIn(check, result['checks'])
                for test, reasons in result['checks'].items():
                    self.assertTrue(reasons)
                    checks = list(result['checks'])
                    self.assertTrue(set(STEPS[test].get('needs', [])) <= set(checks[:checks.index(test)]))
        self.assertIn('generated_from', lookup('sdk/domain/catalog.json')['L0-DOMAINS'])
        self.assertEqual(owner('/capabilities'), 'L0-HOST')
        self.assertEqual(owner('workflow.delivery.republish'), 'L1-GIT')
        self.assertIn('L0-DOMAINS', MODULES['L1-GIT']['depends_on'])


if __name__ == '__main__':
    unittest.main()
