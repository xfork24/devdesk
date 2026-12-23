"""Failure injections for the exact-source quality runner. No production process is started."""
import contextlib
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'scripts/quality'))
import run
from cohort import compare


class QualityEvidence(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.out = Path(folder.name)
        self.step = {'lane': 'static', 'command': ['{python}', '-c', 'print("test")']}
        self.source = {'profile': 'full', 'baseline': 'a', 'head': 'b', 'source_sha256': 'c'}
        self.enterContext(patch.object(run, 'source_identity', return_value=self.source))
        self.enterContext(patch.dict(run.PLAN, steps={'probe': self.step}, scenarios={}, modules={}))
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))

    def invoke(self, *args):
        with patch.object(sys, 'argv', ['run.py', '--output', str(self.out), *args]):
            return run.main()

    def report(self, code):
        self.assertEqual(self.invoke('--report'), code)
        report = json.loads((self.out / 'report.json').read_text())
        self.assertEqual(report['passed'], code == 0)
        return report['steps']['probe']

    def test_cohort_distinguishes_missed_and_uncovered_checks(self):
        impact = {'source': self.source, 'owners': {'path': 'L0-API'}, 'checks': {'probe': ['api']},
                  'execution': {'probe': 'not_run'}}
        review = dict(head='b', reviewer='audit', author='author', blind=True, layers=['L0'],
                      required=['probe', 'other'])
        row = compare(impact, review, ['path'])
        self.assertEqual(row['missing'], ['other'])
        self.assertEqual(row['uncovered'], ['probe'])
        with self.assertRaises(ValueError):
            compare(impact, {**review, 'reviewer': 'author'}, ['path'])

    def test_domain_frontend_candidate_cannot_fill_a_service_sample(self):
        impact = {'source': self.source, 'owners': {'page': 'L3-SOFTWARE-UI'},
                  'checks': {'probe': ['ui']}, 'execution': {'probe': 'passed'}}
        review = dict(head='b', reviewer='audit', author='author', blind=True,
                      layers=['L3'], required=['probe'])
        self.assertEqual(compare(impact, review, ['page'])['layers'], ['L3'])
        with self.assertRaisesRegex(ValueError, 'unrelated layer'):
            compare(impact, {**review, 'layers': ['L2']}, ['page'])

    def test_domain_ui_coverage_preserves_totals_across_layer_rename(self):
        with patch.dict(run.PLAN, coverage_baseline={'web': [6, 10]}):
            for ui in ('L3-Web', 'L2-Web'):
                groups = {key: {'covered': n, 'lines': n + 1}
                          for n, key in enumerate(('L0-Web', 'L2-Worker', ui), 1)}
                report = run.coverage_warning('web', {'groups': groups, 'files': groups})
                self.assertEqual((report['covered'], report['lines']), (6, 9))
                self.assertFalse(report['regressed'])

    def test_full_baseline_emits_impact_and_coverage_gaps(self):
        with patch.object(run, 'git', return_value=b'path\0'), patch.object(
                run, 'selection', return_value={'checks': {'probe': ['api']}}):
            self.assertEqual(self.invoke('--report', '--baseline', 'a'), 1)
            self.assertEqual(run.read_json(self.out / 'impact.json')['uncovered'], ['probe'])
            self.assertEqual(self.invoke('--baseline', 'a'), 0)
            self.assertEqual(self.invoke('--report', '--baseline', 'a'), 0)
            self.assertEqual(run.read_json(self.out / 'impact.json')['uncovered'], [])

    def test_missing_empty_or_changed_log(self):
        self.assertEqual(self.report(1)['status'], 'not_run')
        self.assertEqual(self.invoke(), 0)
        row = self.report(0)
        log = self.out / row['log']
        for value in ('', 'another run\n'):
            log.write_text(value)
            self.assertEqual(self.report(1)['status'], 'insufficient')
            self.assertEqual(self.invoke(), 1)
        log.unlink()
        self.report(1)

    def test_zero_bytes_and_missing_artifact_do_not_pass(self):
        self.step['files'] = ['output.json']
        (self.out / 'output.json').write_text('')
        self.assertEqual(self.invoke(), 1)
        self.report(1)
        (self.out / 'output.json').write_text('{"success":true}')
        self.assertEqual(self.invoke('--retry'), 0)
        self.report(0)
        (self.out / 'output.json').unlink()
        self.report(1)

    def test_process_that_writes_nothing_fails(self):
        self.step['command'][-1] = 'pass'
        self.assertEqual(self.invoke(), 1)
        self.report(1)

    def test_concurrent_first_writer_only_publishes_complete_identity(self):
        path = self.out / 'identity.json'

        def concurrent_writer():
            self.assertFalse(path.exists())
            path.write_text(json.dumps({'source': self.source, 'environment': 'first'}))
            return 'second'

        with patch.object(run.platform, 'platform', concurrent_writer):
            self.assertEqual(run.require_identity(self.out, 'HEAD'), self.source)
        self.assertEqual(run.read_json(path)['environment'], 'first')
        self.assertEqual(list(self.out.iterdir()), [path])

    def test_duplicate_lane_cannot_append_or_commit_over_an_active_attempt(self):
        log = self.out / 'logs/probe.1.log'
        log.parent.mkdir()
        log.write_text('active')
        self.assertEqual(run.run_step(self.out, 'probe', self.source)['status'], 'not_run')
        self.assertEqual(log.read_text(), 'active')
        self.assertFalse((self.out / 'steps/probe.json').exists())

    def test_success_line_cannot_replace_handoff_receipts(self):
        name = 'docker-handoffs'
        with patch.dict(run.PLAN['steps'], {name: self.step}):
            self.assertEqual(run.run_step(self.out, name, self.source)['status'], 'insufficient')
            self.assertEqual(run.verified(self.out, name, self.source)['status'], 'insufficient')
            directory = self.out / 'workflow-handoffs-2'
            directory.mkdir()
            for file in ('calls', 'workflow', 'ticks', 'decisions'):
                (directory / f'{file}.json').write_text('{}')
            counts, files = run.execution_evidence(self.out, name, 2, 'test')
            self.assertTrue(all(files.values()))
            self.assertTrue(counts['missing_tests'])
            row = run.run_step(self.out, name, self.source, retry=True)
            self.assertEqual(row['status'], 'failed')
            self.assertIn('Refusing to reuse', (self.out / row['log']).read_text())

    def test_cross_candidate_splice(self):
        self.assertEqual(self.invoke(), 0)
        for field, value in [('head', 'other'), ('source_sha256', 'changed'), ('profile', 'pr')]:
            with self.subTest(field=field):
                for path in (self.out / 'steps/probe.json', self.out / 'logs/probe.1.json'):
                    row = json.loads(path.read_text())
                    row['source'] = {**self.source, field: value}
                    path.write_text(json.dumps(row))
                self.assertEqual(self.report(1)['reason'], 'candidate mismatch')
                self.assertEqual(self.invoke('--retry'), 1)

    def test_timeout_separate_from_retry_and_first_failure_recoverable(self):
        self.step.update(timeout_sec=0.2, command=['{python}', '-c',
            'import pathlib,sys,time; p=pathlib.Path(sys.argv[1]); print("probe",flush=True); '
            'time.sleep(0 if p.exists() else 10)', '{out}/ready'])
        self.assertEqual(self.invoke(), 1)
        self.assertEqual(self.report(1)['status'], 'timeout')
        (self.out / 'ready').touch()
        self.assertEqual(self.invoke('--retry'), 0)
        row = self.report(0)
        self.assertEqual([r['status'] for r in row['history']], ['timeout', 'passed'])
        (self.out / row['history'][0]['log']).unlink()
        self.report(1)

    def test_failure_then_retry_is_visible(self):
        self.step['command'] = ['{python}', '-c',
            'import pathlib,sys; print("result"); sys.exit(not pathlib.Path(sys.argv[1]).exists())',
            '{out}/ready']
        self.assertEqual(self.invoke(), 1)
        self.assertEqual(self.report(1)['status'], 'failed')
        (self.out / 'ready').touch()
        self.assertEqual(self.invoke(), 1)
        self.assertEqual(self.invoke('--retry'), 0)
        row = self.report(0)
        self.assertEqual([r['status'] for r in row['history']], ['failed', 'passed'])
        self.assertIn('logs/probe.1.log', (self.out / 'report.md').read_text())

    def test_minimum_alone_cannot_hide_an_ignored_named_test(self):
        self.step.update(evidence='rust', minimum=1, required_names=['business_gate'])
        self.step['command'][-1] = ('print("test business_gate ... ignored, reason\\ntest other ... ok\\n'
                                    'test result: ok. 1 passed; 0 failed; 1 ignored;")')
        self.assertEqual(self.invoke(), 1)
        self.assertEqual(self.report(1)['missing_evidence'], ['business_gate'])

    def test_ignored_and_substituted_tests_cannot_supply_named_evidence(self):
        self.step.update(evidence='node', minimum=1, required_names=['business gate'],
                         command=['{python}', '-c', 'import pathlib,sys; print(pathlib.Path(sys.argv[1]).read_text())',
                                  '{out}/result'])
        for log, code in (('ok 1 - business gate # SKIP\nok 2 - other\n# pass 1\n# fail 0\n# skipped 1', 1),
                          ('ok 1 - another gate\n# pass 1\n# fail 0\n# skipped 0', 1),
                          ('ok 1 - business gate\n# pass 1\n# fail 0\n# skipped 0', 0)):
            (self.out / 'result').write_text(log)
            self.assertEqual(self.invoke('--retry'), code)
            self.assertEqual(self.report(code)['missing_evidence'], ['business gate'] if code else [])

    def test_browser_requires_a_real_pass_not_just_a_title_or_count(self):
        self.step.update(evidence='browser', minimum=1, required_names=['approval'])
        test = {'expectedStatus': 'passed', 'status': 'expected', 'results': [{'status': 'passed'}]}
        spec = {'title': 'approval', 'tests': [test]}
        data = {'stats': dict(expected=1, unexpected=0, skipped=0, flaky=0),
                'suites': [{'suites': [{'specs': [spec]}]}]}
        self.step['command'] = ['{python}', '-c', "import os,shutil,sys; print('attempt'); "
                                "shutil.copy(sys.argv[1], os.environ['PLAYWRIGHT_JSON_OUTPUT_FILE'])", '{out}/result']
        for title, actual, code in (('replacement', test, 1),
                                    ('approval', dict(test, status='skipped', results=[]), 1),
                                    ('approval', dict(test, results=[{'status': 'failed'}]), 1),
                                    ('approval', test, 0)):
            spec.update(title=title, tests=[actual])
            (self.out / 'result').write_text(json.dumps(data))
            self.assertEqual(self.invoke('--retry'), code)
            self.assertEqual(self.report(code)['missing_evidence'], ['approval'] if code else [])
        (self.out / self.report(0)['playwright']).write_text('{}')
        self.assertEqual(self.report(1)['status'], 'insufficient')

    def test_command_runner_uses_inspected_id_only_for_its_own_process(self):
        image = 'sha256:' + '1' * 64
        name = 'docker-command-tests'
        self.step.update(docker=True)
        self.step['command'][-1] = (
            "import os; e=os.environ; print('runner'); "
            f"assert e['DEVDESK_TEST_CODEX_IMAGE']==e['DEVDESK_TEST_PROJECT_IMAGE']=={image!r}; "
            "assert e['DEVDESK_PREFLIGHT_REVISION']=='b' and 'DEVDESK_PREFLIGHT_CONFIGURATION' not in e")
        env = {'DEVDESK_TEST_CODEX_IMAGE': 'original', 'DEVDESK_PREFLIGHT_CONFIGURATION': 'override'}
        with patch.dict(run.os.environ, env), patch.dict(run.PLAN['steps'], {name: self.step}), \
                patch.object(run.subprocess, 'check_output', side_effect=['mutable:tag', image]):
            failed = run.run_step(self.out, name, self.source)
            self.assertEqual(failed['status'], 'failed')
            self.assertNotIn('runner', (self.out / failed['log']).read_text())
            self.assertEqual(run.run_step(self.out, name, self.source, retry=True)['status'], 'passed')
            self.assertEqual(run.os.environ['DEVDESK_TEST_CODEX_IMAGE'], 'original')

    def test_the_project_image_exists_only_while_docker_steps_run(self):
        seen = []

        def step(output, name, identity, retry=False):
            seen.append(name)
            if name == 'boom':
                raise RuntimeError('stopped')
            return {'status': 'passed'}

        def script(command, **_):
            seen.append(command[-1].rsplit('/', 1)[-1])

        prepare, remove = 'prepare_project_test_runtime.py', '--remove'
        docker = {'docker': True}
        steps = {'plain': {}, 'docker-handoffs': docker, 'image': docker, 'done': docker, 'boom': docker}
        state = lambda output, name, identity: {'status': 'passed' if name == 'done' else 'not_run'}
        with patch.dict(run.PLAN['steps'], steps), patch.object(run, 'run_step', step), \
                patch.object(run, 'verified', state), patch.object(run.subprocess, 'run', script):
            for names, expected in ((['plain', 'image'], [prepare, 'plain', 'image', remove]),
                                    (['plain', 'docker-handoffs', 'done'], ['plain', 'docker-handoffs', 'done'])):
                seen.clear()
                run.run_steps(self.out, names, self.source)
                self.assertEqual(seen, expected)
            seen.clear()
            with self.assertRaises(RuntimeError):
                run.run_steps(self.out, ['boom'], self.source)
            self.assertEqual(seen, [prepare, 'boom', remove])

    def test_regression_warning_and_denominator(self):
        row = dict(covered=12, lines=100)
        result = {'groups': {'total': row}, 'files': {'module.rs': row}}
        self.assertTrue(run.coverage_warning('rust-production-coverage.json', result)['regressed'])
        result['files'] = {'module.rs': dict(covered=12, lines=95)}
        with self.assertRaisesRegex(ValueError, 'coverage totals'):
            run.coverage_warning('rust-production-coverage.json', result)


if __name__ == '__main__':
    unittest.main()
