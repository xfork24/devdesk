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

    def test_minimum_alone_cannot_hide_a_missing_named_test(self):
        self.step.update(evidence='rust', minimum=1, required_names=['business_gate'])
        self.step['command'][-1] = 'print("test other ... ok\\ntest result: ok. 1 passed; 0 failed; 0 ignored;")'
        self.assertEqual(self.invoke(), 1)
        self.assertEqual(self.report(1)['missing_evidence'], ['business_gate'])

    def test_regression_warning_and_denominator(self):
        row = dict(covered=12, lines=100)
        result = {'groups': {'total': row}, 'files': {'module.rs': row}}
        self.assertTrue(run.coverage_warning('rust-production-coverage.json', result)['regressed'])
        result['files'] = {'module.rs': dict(covered=12, lines=95)}
        with self.assertRaisesRegex(ValueError, 'coverage totals'):
            run.coverage_warning('rust-production-coverage.json', result)


if __name__ == '__main__':
    unittest.main()
