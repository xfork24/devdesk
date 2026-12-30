"""Trusted project runner. Child stdout is always encoded as diagnostic data."""
import contextlib
import hashlib
import importlib.util
import io
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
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


def refuse_overrides(command):
    if {'PATH', 'NODE_OPTIONS', 'NODE_PATH', 'RUSTC_WRAPPER'} & command.get('environment', {}).keys():
        raise ValueError('test runner overrides are not supported')


def repository_sdk(cwd):
    """The CLI of the domain SDK that a package repository carries, unpacked outside of it."""
    bundle = cwd / '.devdesk/ci/sdk.tar.gz'
    recorded = Path(str(bundle) + '.sha256')
    if not bundle.is_file() or not recorded.is_file():
        raise ValueError('the repository carries no domain SDK in .devdesk/ci')
    if recorded.read_text().split() != [hashlib.sha256(bundle.read_bytes()).hexdigest(), bundle.name]:
        raise ValueError('the domain SDK in .devdesk/ci does not match its SHA-256')
    target = Path(tempfile.mkdtemp(prefix='devdesk-sdk-'))
    with tarfile.open(bundle, 'r:gz') as archive:
        # Python 3.11 of the test image has no extraction filters.
        safe = {'filter': 'data'} if hasattr(tarfile, 'data_filter') else {}
        archive.extractall(target, **safe)
    found = list(target.glob('devdesk-domain-sdk-*/cli/devdesk-domain.mjs'))
    if len(found) != 1:
        raise ValueError('the domain SDK in .devdesk/ci is incomplete')
    return found[0]


def domain_command(command, cwd):
    """`npm test` of a domain package, run with the SDK of its repository instead of an
    installed one. The SDK runs the package's tests with one `node --test`."""
    if command['argv'] != ['npm', 'test']:
        return None
    scripts = json.loads((cwd / 'package.json').read_text())['scripts']
    if scripts.get('pretest') or scripts.get('posttest') or scripts['test'] != 'devdesk-domain test .':
        return None
    refuse_overrides(command)
    return dict(command, argv=['node', str(repository_sdk(cwd)), 'test', '.'])


def command_runner(command, cwd):
    # Select the protocol from the frozen invocation, never from arbitrary output.
    argv = command['argv']
    refuse_overrides(command)
    if argv in (['npm', 'test'], ['pnpm', 'test'], ['yarn', 'test']):
        scripts = json.loads((cwd / 'package.json').read_text())['scripts']
        if not (scripts.get('pretest') or scripts.get('posttest')) and re.fullmatch(
                r'node --test(?: [\w./*?-]+)*', scripts['test']):
            argv = scripts['test'].split()
    for prefix, runner in [
        (['node', '--test'], 'node'), (['cargo', 'test'], 'cargo'),
        (['go', 'test', '-v'], 'go'), (['python3', '-m', 'unittest'], 'unittest'),
        (['python3', '-m', 'pytest'], 'pytest'), (['pytest'], 'pytest'),
    ]:
        if argv[:len(prefix)] == prefix:
            if runner == 'node' and any(arg.startswith('-') and arg != '--test-reporter=tap'
                                        for arg in argv[2:]):
                break
            return runner
    raise ValueError('unsupported test command, use a direct test runner')


def command_counts(runner, result):
    '''Check one runner's own complete, non-skipped success report.'''
    text = result.stdout + '\n' + result.stderr
    lines = text.splitlines()

    def require(condition):
        if not condition:
            raise ValueError('missing, ambiguous, skipped or failed project tests')

    if runner == 'cargo':
        # A workspace emits a separate libtest report per binary, including doctests.
        reports = [line for line in lines if line.startswith('test result:')]
        passed = 0
        for line in reports:
            match = re.fullmatch(r'test result: ok\. (\d+) passed; 0 failed; 0 ignored; '
                                 r'0 measured; \d+ filtered out; finished in [\d.]+s', line)
            require(match)
            passed += int(match[1])
        require(len(reports) == len(re.findall(r'^running \d+ tests?$', text, re.M))
                and passed == len(re.findall(r'^test .+ \.\.\. ok$', text, re.M)))
    elif runner == 'go':
        require('PASS' in lines and not re.search(r'^\s*(?:--- (?:SKIP|FAIL):|FAIL\b)', text, re.M))
        names = re.findall(r'^\s*--- PASS: (\S+) ', text, re.M)
        require(sorted(names) == sorted(re.findall(r'^=== RUN\s+(\S+)$', text, re.M)))
        passed = len(names)
    elif runner == 'unittest':
        matches = re.findall(r'^Ran (\d+) tests? in [\d.]+s$', text, re.M)
        require(len(matches) == 1 and result.stderr.rstrip().endswith('\nOK'))
        passed = int(matches[0])
    elif runner == 'pytest':
        matches = re.findall(r'^(?:=+ )?(\d+) passed in [\d.]+s(?: =+)?$', text, re.M)
        require(len(matches) == 1 and not re.search(
            r'\d+ (?:skipped|failed|xfailed|xpassed|errors?|deselected)\b', text))
        passed = int(matches[0])
    else:
        # With no registered tests Node reports the file itself as a success.
        # Both built-in TAP and spec expose that placeholder as a path.
        require(not re.search(r'^(?:ok \d+ - |✔ ).+\.[cm]?[jt]s(?: \([\d.]+ms\))?$',
                              text, re.M))
        rows = re.findall(r'^(?:#|ℹ) (tests|pass|fail|skipped|cancelled|todo) (\d+)$', text, re.M)
        fields = dict(rows)
        require(len(rows) == len(fields) == 6 and fields['tests'] == fields['pass']
                and all(fields[key] == '0' for key in ('fail', 'skipped', 'cancelled', 'todo')))
        passed = int(fields['pass'])
    require(passed > 0)
    return dict(tests=passed, passed=passed, failed=0)


def main(recipe):
    for command in recipe.get('preparation', []):
        if run_command(command).returncode != 0:
            emit('fail', classification='environment')
            emit('summary', counts=dict(tests=0, failed=0, passed=0))
            return 1
    if recipe['runner'] == 'command':
        command, cwd = recipe['command'], Path('/work') / recipe['command'].get('cwd', '.')
        domain = domain_command(command, cwd)
        runner = 'node' if domain else command_runner(command, cwd)
        result = run_command(domain or command)
        counts = command_counts(runner, result)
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
