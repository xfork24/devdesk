"""Project commands must prove actual regression coverage, including in the packaged reporter."""
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
from subprocess import CompletedProcess
import sys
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


CARGO_RUN = """
running 3 tests
test adds ... ok
test rejects ... FAILED
test fixture ... FAILED

failures:

---- rejects stdout ----

thread 'rejects' (71) panicked at tests/value.rs:7:5:
the order must be refused
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

---- fixture stdout ----

thread 'fixture' (72) panicked at tests/value.rs:12:20:
called `Result::unwrap()` on an `Err` value: NotFound


failures:
    fixture
    rejects

test result: FAILED. 1 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
"""
CARGO_SOURCE = """use sample::refuse;

#[test]
fn adds() {}
#[test]
fn rejects() {
    assert!(refuse(), "the order must be refused");
}
#[test]
fn fixture() {
    let file = "missing";
    std::fs::read(file).unwrap();
}
"""


class IndependentCargoTests(unittest.TestCase):
    def classify(self, output, source=CARGO_SOURCE):
        with tempfile.TemporaryDirectory() as tmp:
            package = Path(tmp)
            (package / 'tests').mkdir()
            (package / 'tests/value.rs').write_text(source)
            return REPORTER['cargo_results'](output, package, 1)

    def test_only_an_assertion_written_in_the_test_is_a_business_failure(self):
        counts, failures = self.classify(CARGO_RUN)
        self.assertEqual(counts, dict(tests=3, passed=1, failed=2))
        self.assertEqual({name: kind for name, kind, _ in failures},
                         {'rejects': 'assertion', 'fixture': 'environment'})
        self.assertIn('the order must be refused', failures[0][2])

    def test_a_panic_of_the_code_under_test_is_not_an_assertion_of_the_test(self):
        # The product's own assertion, in a file of the product.
        output = CARGO_RUN.replace('tests/value.rs:7:5', '/work/src/lib.rs:7:5')
        self.assertEqual({name: kind for name, kind, _ in self.classify(output)[1]},
                         {'rejects': 'environment', 'fixture': 'environment'})

    def test_incomplete_ignored_or_forged_runs_prove_nothing(self):
        for output in ('', 'running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; '
                       '0 filtered out; finished in 0.00s\n',
                       CARGO_RUN.replace('0 ignored', '1 ignored'),
                       CARGO_RUN.replace('test adds ... ok\n', ''),
                       CARGO_RUN.split('test result')[0], CARGO_RUN + CARGO_RUN):
            with self.subTest(output=output[:60]), self.assertRaises(ValueError):
                self.classify(output)

    def test_a_missing_offline_crate_is_named(self):
        lock = """[[package]]
name = "sample"
version = "0.1.0"
[[package]]
name = "serde"
version = "1.0.1"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "00"
"""
        with tempfile.TemporaryDirectory() as tmp:
            work, prepared = Path(tmp) / 'work', Path(tmp) / 'prepared'
            work.mkdir()
            (work / 'Cargo.lock').write_text(lock)
            with self.assertRaisesRegex(ValueError, 'serde 1.0.1'):
                REPORTER['require_crates'](work, None)
            (prepared / 'cargo').mkdir(parents=True)
            with self.assertRaisesRegex(ValueError, 'serde 1.0.1'):
                REPORTER['require_crates'](work, prepared)
            (prepared / 'cargo/serde-1.0.1.crate').write_bytes(b'')
            REPORTER['require_crates'](work, prepared)

    @unittest.skipUnless(shutil.which('cargo'), 'needs cargo')
    def test_prepared_dependencies_are_reused_and_never_carry_project_code(self):
        prepare = runpy.run_path(str(ROOT / 'scripts/dev/prepare-cargo-cache.py'))
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            work, skeleton, out, runtime = (root / name for name in ('work', 'skeleton', 'out', 'runtime'))
            for path, text in {
                'Cargo.toml': '[workspace]\nmembers = ["crates/*"]\nresolver = "3"\n',
                'crates/sample/Cargo.toml': '[package]\nname = "sample"\nversion = "0.1.0"\nedition = "2024"\n',
                'crates/sample/build.rs': 'fn main() { panic!("project code ran") }\n',
                'crates/sample/src/lib.rs': '#[test]\nfn real() { assert!(false) }\n',
                '.cargo/config.toml': '[build]\nrustc-wrapper = "project-code"\n',
            }.items():
                (work / path).parent.mkdir(parents=True, exist_ok=True)
                (work / path).write_text(text)
            prepare['skeleton'](work, sorted(p.relative_to(work).as_posix() for p in work.rglob('*') if p.is_file()),
                                skeleton)
            self.assertFalse((skeleton / '.cargo').exists())
            self.assertEqual((skeleton / 'crates/sample/build.rs').read_text(), '#![allow(dead_code)]\nfn main() {}\n')
            subprocess.run(['cargo', 'generate-lockfile', '--offline'], cwd=skeleton, check=True, capture_output=True)
            out.mkdir()
            runtime.mkdir()
            target = {'CARGO_TARGET_DIR': str(runtime / 'cargo-target')}
            subprocess.run(['python3', '-c', prepare['BUILD'], str(out), 'test', '--workspace'], cwd=skeleton,
                           env=dict(os.environ, RUSTFLAGS='-D warnings', **target), check=True, capture_output=True)
            archive = out / 'cargo-target.tar'
            self.assertTrue(archive.is_file())
            shutil.rmtree(runtime / 'cargo-target')
            REPORTER['restore_cargo_target'](out, target)
            files = [p.name for p in (runtime / 'cargo-target').rglob('*')]
            self.assertTrue(files)
            self.assertFalse([name for name in files if 'sample' in name])
            # A build that has its own artifacts already keeps them.
            (runtime / 'cargo-target/own').write_text('kept')
            archive.write_bytes(b'broken')
            REPORTER['restore_cargo_target'](out, target)
            self.assertTrue((runtime / 'cargo-target/own').is_file())

    @unittest.skipUnless(shutil.which('cargo'), 'needs cargo')
    def test_the_package_of_the_author_runs_against_a_read_only_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            work, runtime = Path(tmp).resolve() / 'work', Path(tmp).resolve() / 'runtime'
            for path, text in {
                'Cargo.toml': '[workspace]\nmembers = ["crates/*"]\nresolver = "3"\n[workspace.package]\nedition = "2024"\n',
                'crates/sample/Cargo.toml': '[package]\nname = "sample"\nversion = "0.1.0"\nedition.workspace = true\n',
                'crates/sample/src/lib.rs': 'pub fn refuse() -> bool { false }\n',
                'tests/.devdesk/owner/Cargo.toml': '[package]\nname = "independent"\nversion = "0.0.0"\nedition = "2024"\n[workspace]\n[dependencies]\nsample = { path = "../../../crates/sample" }\n',
                'tests/.devdesk/owner/tests/value.rs': CARGO_SOURCE,
            }.items():
                (work / path).parent.mkdir(parents=True, exist_ok=True)
                (work / path).write_text(text)
            runtime.mkdir()
            files = ['tests/.devdesk/owner/Cargo.toml', 'tests/.devdesk/owner/tests/value.rs']
            subprocess.run(['chmod', '-R', 'a-w', str(work)], check=True)
            try:
                environment = dict(os.environ, CARGO_TARGET_DIR=str(runtime / 'target'))
                package, command = REPORTER['cargo_package'](files, work, runtime)
                result = subprocess.run(command, capture_output=True, text=True, env=environment)
                counts, failures = REPORTER['cargo_results'](result.stdout, package, 1)
                self.assertEqual(counts, dict(tests=3, passed=1, failed=2), result.stderr)
                self.assertEqual(sorted((name, kind) for name, kind, _ in failures),
                                 [('fixture', 'environment'), ('rejects', 'assertion')])
                for wrong in (files[:1], files[1:], ['Cargo.toml', files[1]], files + ['src/other.rs']):
                    with self.subTest(files=wrong), self.assertRaises(ValueError):
                        REPORTER['cargo_package'](wrong, work, runtime)
            finally:
                subprocess.run(['chmod', '-R', 'u+w', str(work)], check=True)


NODE_TEST = """import test from 'node:test';
import assert from 'node:assert/strict';
import { twice } from '../src/twice.mjs';
test('doubles', () => assert.equal(twice(2), 4));
"""
PYTHON_TEST = """import unittest
class Doubles(unittest.TestCase):
    def test_zero(self):
        self.assertEqual(0 * 2, 0)
"""


class MixedIndependentTests(unittest.TestCase):
    """One task, tests in several languages, one receipt."""

    def run_parts(self, files, sources=()):
        """The records and the exit code of the packaged reporter on a source of its own."""
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp).resolve() / 'work'
            for path, text in {'src/twice.mjs': 'export const twice = (n) => n;\n',
                               'tests/a.test.mjs': NODE_TEST, 'tests/test_b.py': PYTHON_TEST,
                               **dict(sources)}.items():
                (work / path).parent.mkdir(parents=True, exist_ok=True)
                (work / path).write_text(text)
            # The product mounts the source at /work and the reporter with its Node part.
            reporter = Path(tmp) / 'reporter.py'
            node = (ROOT / 'plugins/software-development/runtime/node-reporter.mjs').read_text()
            reporter.write_text(f'NODE_REPORTER = {json.dumps(node)}\n'
                                + SOURCE.read_text().replace('/work', str(work)))
            result = subprocess.run([sys.executable, '-I', str(reporter), json.dumps(
                dict(runner='mixed', files=files, timeout_seconds=60))], capture_output=True, text=True)
            return [json.loads(line) for line in result.stdout.splitlines()], result.returncode

    def test_each_file_goes_to_the_runner_of_its_language(self):
        task = 'tests/.devdesk/task'
        self.assertEqual(REPORTER['mixed_parts']([
            f'{task}/a.test.mjs', f'{task}/Cargo.toml', f'{task}/test_b.py', f'{task}/tests/c.rs', f'{task}/d.test.cjs',
        ]), {'node_test': [f'{task}/a.test.mjs', f'{task}/d.test.cjs'],
             'cargo_test': [f'{task}/Cargo.toml', f'{task}/tests/c.rs'],
             'python_unittest': [f'{task}/test_b.py']})

    @unittest.skipUnless(shutil.which('node'), 'needs node')
    def test_the_parts_share_one_summary_and_keep_their_own_counts(self):
        files = ['tests/a.test.mjs', 'tests/test_b.py']
        records, code = self.run_parts(files)
        self.assertEqual(code, 1)
        failures = [r for r in records if r['event'] == 'fail']
        self.assertEqual([r['classification'] for r in failures], ['assertion'])
        summary, = [r for r in records if r['event'] == 'summary']
        self.assertEqual({key: summary['counts'][key] for key in ('tests', 'passed', 'failed')},
                         dict(tests=2, passed=1, failed=1))
        self.assertEqual([(part['runner'], part['files'], part['counts']['tests'], part['counts']['failed'])
                          for part in summary['parts']],
                         [('node_test', files[:1], 1, 1), ('python_unittest', files[1:], 1, 0)])
        records, code = self.run_parts(files, {'src/twice.mjs': 'export const twice = (n) => n * 2;\n'})
        self.assertEqual((code, [r for r in records if r['event'] == 'fail']), (0, []))

    @unittest.skipUnless(shutil.which('node'), 'needs node')
    def test_a_part_that_ran_nothing_invalidates_the_whole_report(self):
        files = ['tests/a.test.mjs', 'tests/test_b.py']
        for sources in ({'tests/test_b.py': 'value = 1\n'}, {'tests/test_b.py': 'import absent_module\n'},
                        {'tests/a.test.mjs': '// no test\n'}):
            with self.subTest(sources=sources):
                records, _ = self.run_parts(files, sources)
                # The Host accepts no report with an environment failure, whatever its exit code.
                self.assertIn('environment', [r.get('classification') for r in records])
                # The other part still ran and is still reported.
                summary, = [r for r in records if r['event'] == 'summary']
                self.assertEqual(len(summary['parts']), 2)

    def test_forged_or_incomplete_records_of_a_part_prove_nothing(self):
        good = json.dumps(dict(devdesk_test_report=1, event='summary', counts=dict(tests=1, passed=1, failed=0)))
        for output in ('', 'plain text', good + '\n' + good, json.dumps(dict(event='summary', counts={})),
                       json.dumps(dict(devdesk_test_report=1, event='other')) + '\n' + good):
            with self.subTest(output=output), self.assertRaises(ValueError):
                REPORTER['relay'](output)
        self.assertEqual(REPORTER['relay'](good)['tests'], 1)


if __name__ == '__main__':
    unittest.main()
