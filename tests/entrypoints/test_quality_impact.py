"""Check production and public-entry ownership, selection closure and fallback."""
from pathlib import Path
import json
import re
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts/quality'))
from impact import MODULES, PLAN, ROOT, RPC, STEPS, lookup, module_inventory, owner, selection


def rust_test_sources(command):
    """Locate library tests and the selected integration binaries and their direct modules."""
    package = command[command.index('-p') + 1].removeprefix('devdesk-')
    crate = ROOT / 'crates' / package
    if '--bin' in command:
        # Host test modules live outside their declaring files. These filters
        # use test names only, independent of the parent module path.
        for source in (crate / 'src').rglob('*.rs'):
            for path in re.findall(r'#\[path = "([^"]+\.rs)"\]\s*mod \w+;', source.read_text()):
                yield '', (source.parent / path).read_text()
            # Unit modules next to mod.rs or main.rs can use Rust's default path.
            if source.name in ('mod.rs', 'main.rs'):
                for name in re.findall(r'^mod (\w+_tests);$', source.read_text(), re.MULTILINE):
                    sibling = source.with_name(name + '.rs')
                    if sibling.is_file():
                        yield '', sibling.read_text()
    if '--lib' in command:
        src = crate / 'src'
        for path in src.rglob('*.rs'):
            module = path.relative_to(src).with_suffix('').parts
            if module[-1] in ('lib', 'mod'):
                module = module[:-1]
            source, marker, tests = path.read_text().partition('mod tests {')
            if marker:
                yield '::'.join((*module, 'tests', '')), tests
            elif re.search(r'^(?:pub\(crate\) )?mod tests;$', source, re.MULTILINE):
                sibling = src.joinpath(*module, 'tests.rs')
                if sibling.is_file():
                    yield '::'.join((*module, 'tests', '')), sibling.read_text()
    directory = crate / 'tests'
    for i, flag in enumerate(command):
        if flag != '--test':
            continue
        target = (directory / f'{command[i + 1]}.rs').read_text()
        yield '', target
        modules = re.findall(r'#\[path = "(support/[^"]+)"\]\s*mod (\w+);', target)
        for path, name in modules:
            yield name + '::', (directory / path).read_text()


def selected_rust_tests(command):
    args = command[command.index('--') + 1:] if '--' in command else []
    filters = [arg for arg in args if not arg.startswith('-')]
    for prefix, text in rust_test_sources(command):
        pattern = r'#\[(?:tokio::)?test\]\s*(#\[ignore[^\n]*\])?\s*(?:async )?fn (\w+)\('
        for ignored, test in re.findall(pattern, text):
            if ignored and not {'--ignored', '--include-ignored'}.intersection(args):
                continue
            if not ignored and '--ignored' in args:
                continue
            full = prefix + test
            if not filters or any(f == full if '--exact' in args else f in full for f in filters):
                yield test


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
        for name, step in STEPS.items():
            if not step.get('required_names'):
                continue
            with self.subTest(step=name):
                args = step['command']
                required = set(step['required_names'])
                if step['evidence'] == 'rust':
                    self.assertFalse(required.difference(selected_rust_tests(args)))
                else:
                    files = [(ROOT / path) for path in args if path.endswith('.mjs')]
                    if step['evidence'] == 'browser':
                        grep = args[args.index('--grep') + 1]
                        files = []
                        for pattern in (a for a in args if a.endswith('.spec.ts')):
                            file, = (ROOT / 'tests/browser').rglob(pattern)
                            files.append(file)
                        for test in required:
                            self.assertRegex(test, grep)
                    source = '\n'.join(path.read_text() for path in files)
                    for test in required:
                        self.assertIn(test, source)

    def test_delivery_changes_select_real_runner_and_decision_cases(self):
        self.assertIn('engineering-evidence', MODULES['L0-STORE']['checks'])
        self.assertEqual(STEPS['engineering-evidence']['command'][1:],
                         ['-m', 'unittest', 'discover', '-s', 'tests/live', '-p', 'test_*.py'])
        for module, check in (('L0-HOST', 'rust-principals'), ('L0-HOST', 'docker-handoffs'),
                              ('L1-GIT', 'docker-handoffs'), ('L0-CONFIG', 'browser-configuration'),
                              ('L3-SOFTWARE-UI', 'browser-configuration')):
            with self.subTest(module=module, check=check):
                self.assertIn(check, MODULES[module]['checks'])
        self.assertEqual(len(STEPS['browser-configuration'].get('required_names', [])), 7)
        # --module runs the module's own checks without scenario expansion.
        self.assertIn('rust-export', MODULES['L1-GIT']['checks'])
        for path, expected in (
                ('crates/host/src/transport/sessions/principals.rs', {'rust-principals'}),
                ('crates/host/src/workspace/runtime/workflow_live.rs', {'docker-handoffs'}),
                ('web/src/kit/ConfigurationList.tsx', {'browser-configuration'}),
                ('crates/core/src/workflow/evidence/operation_evidence.rs', {'rust-orchestration'}),
                ('crates/engineering/src/platform/delivery/mod.rs', {'rust-engineering-candidate'}),
                ('crates/engineering-adapters/src/execution/command_tests.rs',
                 {'docker-command-tests', 'docker-delivery'}),
                ('plugins/software-development/web/src/FeatureBranchQueue.tsx', {'browser-delivery'}),
                ('plugins/software-development/web/src/workflow/manager/delivery-review.ts',
                 {'node-delivery', 'browser-delivery'})):
            with self.subTest(path=path):
                result = selection([path])
                self.assertFalse(result['full_suite_reasons'])
                self.assertTrue(expected <= result['checks'].keys())
        for name, flag in (('docker-command-tests', '--ignored'), ('docker-handoffs', '--ignored'),
                           ('rust-engineering-candidate', '--include-ignored')):
            command = list(STEPS[name]['command'])
            command.remove(flag)
            self.assertTrue(set(STEPS[name]['required_names']).difference(selected_rust_tests(command)))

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

    def test_domain_handlers_and_frontend_contributions_have_separate_owners(self):
        manifest = json.loads((ROOT / 'plugins/software-development/domain.json').read_text())
        handlers = manifest['runtime']['handlers']
        bindings = [b['contribution'] for t in manifest['ui']['targets'] for b in t['bindings']]
        self.assertEqual({owner(key) for key in handlers}, {'L2-SOFTWARE-POLICY'})
        self.assertEqual({owner(key) for key in bindings}, {'L3-SOFTWARE-UI'})
        self.assertIn('L2-SOFTWARE-POLICY', MODULES['L3-SOFTWARE-UI']['depends_on'])
        self.assertNotIn('L3-SOFTWARE-UI', MODULES['L2-SOFTWARE-POLICY']['depends_on'])

    def test_layer_selection_and_prerequisite_order(self):
        for key, name, check in (
                ('workflow.execution.reconcile', 'L0-WORKFLOW', 'rust-orchestration'),
                ('tests.project', 'L1-TEST', 'docker-delivery'),
                ('plugins/software-development/runtime/worker.mjs', 'L2-SOFTWARE-POLICY', 'node-delivery'),
                ('plugins/software-development/web/src/workflow/manager/WorkflowController.tsx',
                 'L3-SOFTWARE-UI', 'browser-recovery')):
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
