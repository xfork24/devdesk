"""Trusted project runner. Child stdout is always encoded as diagnostic data."""
import contextlib
import importlib.util
import io
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import unittest


def emit(event, **fields):
    print(json.dumps(dict(devdesk_test_report=1, event=event, **fields)), flush=True)


def diagnostic(output, source='test:stdout'):
    if output:
        emit('diagnostic', source=source, diagnostic={'message': output})


def run_command(command):
    root = Path('/work').resolve()
    cwd = (root / command.get('cwd', '.')).resolve(strict=True)
    if not cwd.is_relative_to(root):
        raise ValueError('project command cwd escapes the frozen revision')
    environment = dict(os.environ, **command.get('environment', {}))
    result = subprocess.run(command['argv'], cwd=cwd, env=environment,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    diagnostic(result.stdout)
    diagnostic(result.stderr, 'test:stderr')
    return result


def command_counts(result):
    """Only count tests reported by the invoked runner. Exit 0 alone proves no coverage."""
    text = result.stdout + '\n' + result.stderr
    cargo = re.findall(r'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed;', text, re.M)
    if cargo:
        passed, failed = map(sum, zip(*[(int(p), int(f)) for p, f in cargo]))
    elif go := re.findall(r'^--- (PASS|FAIL): \S+ ', text, re.M):
        passed, failed = go.count('PASS'), go.count('FAIL')
    elif unit := re.search(r'^Ran (\d+) tests? in [\d.]+s\s+OK\s*$', text, re.M):
        passed, failed = int(unit[1]), 0
    elif pytest := re.search(r'^(?:=+ )?(\d+) passed in [\d.]+s(?: =+)?$', text, re.M):
        passed, failed = int(pytest[1]), 0
    else:
        # Node's TAP and spec summaries use the same totals with distinct prefixes.
        fields = dict(re.findall(r'^(?:#|ℹ) (tests|pass|fail|skipped|cancelled|todo) (\d+)$', text, re.M))
        passed, failed = int(fields.get('pass', 0)), int(fields.get('fail', 0))
        if int(fields.get('tests', 0)) != passed + failed:
            raise ValueError('missing or inconsistent project test totals')
    return dict(tests=passed + failed, passed=passed, failed=failed)


def main(recipe):
    for command in recipe.get('preparation', []):
        if run_command(command).returncode != 0:
            emit('fail', classification='environment')
            emit('summary', counts=dict(tests=0, failed=0, passed=0))
            return 1
    if recipe['runner'] == 'command':
        result = run_command(recipe['command'])
        counts = command_counts(result)
        if result.returncode or not counts['tests'] or counts['failed']:
            emit('fail', classification='environment')
            emit('summary', counts=counts)
            return 1
        emit('summary', counts=counts)
        return 0
    suite = unittest.TestSuite()
    captured = io.StringIO()
    with contextlib.redirect_stdout(captured), contextlib.redirect_stderr(captured):
        sys.path.insert(0, '/work')
        for index, file in enumerate(recipe['files']):
            path = (Path('/work') / file).resolve(strict=True)
            if not path.is_relative_to(Path('/work')):
                raise ValueError('test file escapes the frozen revision')
            spec = importlib.util.spec_from_file_location('devdesk_test_' + str(index), path)
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
            suite.addTests(unittest.defaultTestLoader.loadTestsFromModule(module))
        result = unittest.TextTestRunner(stream=captured, verbosity=2).run(suite)
    diagnostic(captured.getvalue())
    for _, message in result.failures:
        emit('fail', classification='assertion', diagnostic={'message': message})
    for _, message in result.errors:
        emit('fail', classification='environment', diagnostic={'message': message})
    # Skips and expected failures cannot establish newly working behavior.
    if result.skipped or result.expectedFailures or result.unexpectedSuccesses:
        emit('fail', classification='environment')
    failed = len(result.failures) + len(result.errors) + len(result.unexpectedSuccesses)
    failed += bool(result.skipped or result.expectedFailures)
    emit('summary', counts=dict(tests=result.testsRun, failed=failed,
                               passed=result.testsRun - failed))
    return int(failed != 0)


if __name__ == '__main__':
    try:
        code = main(json.loads(sys.argv[1]))
    except Exception as error:
        emit('fail', classification='environment', diagnostic={'message': repr(error)})
        emit('summary', counts=dict(tests=0, failed=0, passed=0))
        code = 1
    sys.exit(code)
