"""Project commands must prove actual regression coverage, including in the packaged reporter."""
from pathlib import Path
import runpy
import shutil
import subprocess
from subprocess import CompletedProcess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / 'plugins/software-development/runtime/project-tests.py'
REPORTER = runpy.run_path(str(SOURCE))


class ProjectCommandReport(unittest.TestCase):
    def test_real_empty_node_file_is_not_a_test(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source = root / 'empty.test.mjs'
            (root / 'package.json').write_text('{"scripts":{"test":"node --test"}}')
            for body, empty in [('', True), ("import test from 'node:test'; test('real', () => {});", False)]:
                source.write_text(body)
                for argv in (['node', '--test'], ['node', '--test', '--test-reporter=tap'], ['npm', 'test']):
                    runner = REPORTER['command_runner']({'argv': argv}, root)
                    result = subprocess.run(argv, cwd=root, capture_output=True, text=True, check=True)
                    if empty:
                        with self.assertRaises(ValueError):
                            REPORTER['command_counts'](runner, result)
                    else:
                        self.assertEqual(REPORTER['command_counts'](runner, result)['tests'], 1)

    def test_disallow_echo_and_runner_overrides(self):
        self.assertEqual(SOURCE.read_bytes(), (ROOT / 'tests/fixtures/reporters/project-tests.py').read_bytes())
        runner = REPORTER['command_runner']
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'package.json').write_text('{"scripts":{"test":"echo pass"}}')
            for argv in (['python3', '-c', 'print("1 passed in 0.00s")'], ['npm', 'test'],
                         ['node', '--test', '--test-reporter=custom'], ['sh', '-c', 'true']):
                with self.assertRaises(ValueError):
                    runner({'argv': argv}, root)
            with self.assertRaises(ValueError):
                runner({'argv': ['cargo', 'test'], 'environment': {'PATH': '/work'}}, root)
            (root / 'package.json').write_text('{"scripts":{"test":"node --test test/*.mjs"}}')
            self.assertEqual(runner({'argv': ['npm', 'test']}, root), 'node')

    def test_pnpm_and_yarn_test_are_accepted_like_npm_test(self):
        runner = REPORTER['command_runner']
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'package.json').write_text('{"scripts":{"test":"node --test"}}')
            for argv in (['npm', 'test'], ['pnpm', 'test'], ['yarn', 'test']):
                self.assertEqual(runner({'argv': argv}, root), 'node')
            (root / 'package.json').write_text('{"scripts":{"test":"node --test test/*.mjs"}}')
            for argv in (['npm', 'test'], ['pnpm', 'test'], ['yarn', 'test']):
                self.assertEqual(runner({'argv': argv}, root), 'node')

    def test_pnpm_and_yarn_test_reject_indirect_scripts_like_npm_test(self):
        runner = REPORTER['command_runner']
        for script in ('echo pass', 'node --test --test-reporter=custom'):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / 'package.json').write_text('{"scripts":{"test":"%s"}}' % script)
                for argv in (['npm', 'test'], ['pnpm', 'test'], ['yarn', 'test']):
                    with self.assertRaises(ValueError):
                        runner({'argv': argv}, root)
        for extra in ('pretest', 'posttest'):
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / 'package.json').write_text(
                    '{"scripts":{"test":"node --test","%s":"echo prep"}}' % extra)
                for argv in (['npm', 'test'], ['pnpm', 'test'], ['yarn', 'test']):
                    with self.assertRaises(ValueError):
                        runner({'argv': argv}, root)

    def test_a_domain_package_runs_with_the_sdk_of_its_repository(self):
        template = ROOT / 'sdk/domain/templates/package-v3'
        prepare, npm = REPORTER['domain_command'], {'argv': ['npm', 'test']}
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copy(template / 'package.json', root)
            with self.assertRaisesRegex(ValueError, 'carries no domain SDK'):
                prepare(npm, root)
            shutil.copytree(template / '.devdesk/ci', root / '.devdesk/ci')
            argv = prepare(npm, root)['argv']
            self.assertEqual((argv[0], argv[2:]), ('node', ['test', '.']))
            usage = subprocess.run([*argv[:2], 'test', str(root)], capture_output=True, text=True)
            self.assertIn('domain.json', usage.stderr + usage.stdout)
            with self.assertRaises(ValueError):
                prepare({**npm, 'environment': {'NODE_OPTIONS': '-r ./x'}}, root)
            (root / '.devdesk/ci/sdk.tar.gz.sha256').write_text('0  sdk.tar.gz')
            with self.assertRaisesRegex(ValueError, 'SHA-256'):
                prepare(npm, root)
            (root / 'package.json').write_text('{"scripts":{"test":"node --test"}}')
            self.assertIsNone(prepare(npm, root))

    def test_success_and_incomplete_or_skipped_runs(self):
        cargo = ('running 1 test\ntest a ... ok\ntest result: ok. 1 passed; 0 failed; '
                 '0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n')
        go = '=== RUN   TestOne\n--- PASS: TestOne (0.00s)\nPASS\n'
        node = '# tests 1\n# pass 1\n# fail 0\n# cancelled 0\n# skipped 0\n# todo 0\n'
        unit = 'Ran 1 test in 0.001s\n\nOK\n'
        for argv, good, bad in [
            ('cargo test --workspace', cargo, [cargo.replace('0 ignored', '1 ignored'), cargo.split('\n')[2]]),
            ('go test -v ./...', go, [go + '--- SKIP: TestTwo (0.00s)\n', go + 'FAIL\n']),
            ('node --test --test-reporter=tap', node, [node.replace('pass 1', 'pass 0') + node,
                                                        node.replace('skipped 0', 'skipped 1'), node + node]),
            ('python3 -m unittest discover -s tests', unit, [unit + unit, unit + 'OK (skipped=1)\n']),
            ('python3 -m pytest', '1 passed in 0.01s\n', ['1 passed, 1 skipped in 0.01s\n']),
        ]:
            with self.subTest(argv=argv):
                runner = REPORTER['command_runner']({'argv': argv.split()}, ROOT)
                def count(text):
                    streams = ('', text) if runner == 'unittest' else (text, '')
                    return REPORTER['command_counts'](runner, CompletedProcess(argv.split(), 0, *streams))
                self.assertEqual(count(good), {'tests': 1, 'passed': 1, 'failed': 0})
                for wrong in [*bad, '', 'no tests']:
                    with self.assertRaises(ValueError):
                        count(wrong)


if __name__ == '__main__':
    unittest.main()
