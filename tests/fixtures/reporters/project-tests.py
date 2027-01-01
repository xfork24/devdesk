"""Trusted project runner. Child stdout is always encoded as diagnostic data."""
import base64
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
import tomllib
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


# The Rust sandbox replaces crates.io with the crates prepared for it.
CARGO_SOURCES = Path('/.cargo/config.toml')


def require_crates(source, prepared):
    '''Name what the offline registry lacks. Cargo itself stops at the first missing crate.'''
    lock = source / 'Cargo.lock'
    packages = tomllib.loads(lock.read_text())['package'] if lock.is_file() else []
    missing = [f"{package['name']} {package['version']}" for package in packages if 'source' in package and not (
        prepared and (prepared / 'cargo' / f"{package['name']}-{package['version']}.crate").is_file())]
    if missing:
        raise ValueError('offline Rust dependencies are not prepared: ' + ', '.join(missing)
                         + '. Run scripts/dev/prepare-cargo-cache.py with this Cargo.lock')


def restore_cargo_target(prepared, environment):
    '''Start from the compiled third-party crates instead of an empty target directory.

    The archive is read-only and holds no code of any project, so no run can change what another
    one tests. Cargo builds again whatever differs in version, features or profile.'''
    archive, target = prepared / 'cargo-target.tar', Path(environment['CARGO_TARGET_DIR'])
    if not archive.is_file() or (target.is_dir() and any(target.iterdir())):
        return
    target.mkdir(parents=True, exist_ok=True)
    with tarfile.open(archive) as packed:
        # Python 3.11 of the test image has no extraction filters.
        safe = {'filter': 'data'} if hasattr(tarfile, 'data_filter') else {}
        packed.extractall(target, **safe)


def cargo_package(files, source, runtime):
    '''The author's Cargo package among the source, where Cargo can write its lock.

    Its path dependencies keep working: everything beside the package links to the source.'''
    manifests = [Path(file) for file in files if Path(file).name == 'Cargo.toml']
    if len(manifests) != 1 or manifests[0].parent == Path('.'):
        raise ValueError('Rust tests need the Cargo.toml of their own package among the recipe files')
    home = manifests[0].parent
    if any(not Path(file).is_relative_to(home) for file in files):
        raise ValueError('every Rust test file belongs to the package of the test')
    names = sorted(Path(file).stem for file in files
                   if Path(file).suffix == '.rs' and Path(file).parent == home / 'tests')
    if not names:
        raise ValueError('Rust tests belong directly in tests/ of their package')
    origin, target = source, runtime / 'independent'
    target.mkdir()
    for part in home.parts:
        for entry in origin.iterdir():
            if entry.name != part:
                (target / entry.name).symlink_to(entry)
        origin, target = origin / part, target / part
        target.mkdir()
    for entry in origin.rglob('*'):
        path = target / entry.relative_to(origin)
        if entry.is_dir():
            path.mkdir(exist_ok=True)
        else:
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(entry.read_bytes())
    if not (target / 'Cargo.lock').exists() and (source / 'Cargo.lock').is_file():
        (target / 'Cargo.lock').write_bytes((source / 'Cargo.lock').read_bytes())
    return target, ['cargo', 'test', '--offline', '--no-fail-fast', '--manifest-path',
                    str(target / 'Cargo.toml'), *(arg for name in names for arg in ('--test', name))]


def cargo_results(output, package, binaries):
    '''The counts libtest printed, and for every failure whether an assertion of the test caused it.'''
    reports = re.findall(r'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; '
                         r'\d+ measured; \d+ filtered out; finished in [\d.]+s$', output, re.M)
    passed = re.findall(r'^test (.+?)(?: - should panic)? \.\.\. ok$', output, re.M)
    failed = re.findall(r'^test (.+?)(?: - should panic)? \.\.\. FAILED$', output, re.M)
    if (len(reports) != binaries or len(re.findall(r'^running \d+ tests?$', output, re.M)) != binaries
            or [sum(int(row[i]) for row in reports) for i in range(3)] != [len(passed), len(failed), 0]
            or not passed + failed):
        raise ValueError('missing, ambiguous or ignored Rust tests')
    sections = re.split(r'^---- (.+) stdout ----$', output, flags=re.M)[1:]
    details = {}
    for name, body in zip(sections[::2], sections[1::2]):
        details.setdefault(name, []).append(re.split(r'^failures:$', body, flags=re.M)[0].strip())
    failures = []
    for name in failed:
        message = details[name].pop(0) if details.get(name) else ''
        failures.append((name, 'assertion' if asserted(name, message, package) else 'environment', message))
    return dict(tests=len(passed) + len(failed), passed=len(passed), failed=len(failed)), failures


def asserted(name, message, package):
    '''A custom message hides the macro, so the place that panicked decides, not the text.'''
    if 'test did not panic as expected' in message:
        return True
    places = re.findall(r"^thread '(.+)' (?:\(\d+\) )?panicked at (.+):(\d+):(\d+):$", message, re.M)
    places = [place[1:] for place in places if place[0] == name]
    if not places:
        return False
    file, line, column = places[-1]
    path = (package / file).resolve()
    if not path.is_relative_to(package.resolve()) or not path.is_file():
        return False
    rows = path.read_text().splitlines()
    row = rows[int(line) - 1] if int(line) <= len(rows) else ''
    return re.match(r'(?:\w+::)*(?:debug_)?assert\w*!', row[int(column) - 1:]) is not None


def run_cargo_tests(files):
    runtime = Path(os.environ['DEVDESK_RUNTIME_DIR'])
    package, argv = cargo_package(files, Path('/work'), runtime)
    # Tests that do not compile on this revision say nothing about its behavior.
    if run_command({'argv': argv + ['--no-run']}).returncode:
        raise ValueError('the Rust tests do not compile on this revision')
    result = run_command({'argv': argv})
    counts, failures = cargo_results(result.stdout, package, argv.count('--test'))
    if bool(result.returncode) != bool(failures):
        raise ValueError('cargo test did not finish')
    for name, classification, message in failures:
        emit('fail', classification=classification, diagnostic={'message': f'{name}\n{message}'})
    return counts


NODE_FILES = {'.js', '.mjs', '.cjs', '.ts', '.mts', '.cts'}


def mixed_parts(files):
    '''The files of each runner. The Host applies the same rule before it freezes the recipe.'''
    parts = {'node_test': [], 'cargo_test': [], 'python_unittest': []}
    for file in files:
        suffix = Path(file).suffix
        parts['node_test' if suffix in NODE_FILES else 'python_unittest' if suffix == '.py' else 'cargo_test'
              ].append(file)
    return {runner: own for runner, own in parts.items() if own}


def relay(output):
    '''Pass on the records another reporter printed and return the counts of its one summary.'''
    counts = []
    for line in output.splitlines():
        record = json.loads(line)
        if record.get('devdesk_test_report') != 1 or record.get('event') not in ('fail', 'diagnostic', 'summary'):
            raise ValueError('a part of the tests printed something else than its report')
        if record['event'] == 'summary':
            counts.append(record['counts'])
        else:
            print(line, flush=True)
    if len(counts) != 1:
        raise ValueError('a part of the tests did not finish')
    return counts[0]


def run_reporter(argv):
    result = subprocess.run(argv, cwd='/work', stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    diagnostic(result.stderr, 'test:stderr')
    counts = relay(result.stdout)
    if bool(result.returncode) != bool(counts['failed']):
        raise ValueError('a part of the tests did not finish')
    return counts


def run_node_tests(files):
    # The Host puts the Node reporter in front of this program. As a URL it has no file that a test could change.
    source = base64.b64encode(NODE_REPORTER.encode()).decode()
    return run_reporter(['node', '--test', '--test-reporter=data:text/javascript;base64,' + source,
                         *(f'/work/{file}' for file in files)])


def run_python_tests(files):
    # In a process of its own: its tests must not reach the records of the other parts.
    return run_reporter([sys.executable, '-I', __file__, json.dumps({'runner': 'python_unittest', 'files': files})])


def run_mixed_tests(files):
    '''Every part runs, also after another one failed. One that ran nothing spoils the whole report.'''
    run = {'node_test': run_node_tests, 'cargo_test': run_cargo_tests, 'python_unittest': run_python_tests}
    parts = []
    for runner, own in mixed_parts(files).items():
        try:
            counts = run[runner](own)
            if not counts['tests']:
                raise ValueError('no test ran')
        except Exception as error:
            emit('fail', classification='environment', diagnostic={'message': f'{runner}: {error!r}'})
            counts = dict(tests=0, passed=0, failed=0)
        parts.append(dict(runner=runner, files=own, counts=counts))
    names = ('tests', 'passed', 'failed', 'skipped', 'cancelled', 'todo')
    counts = {name: sum(part['counts'].get(name, 0) for part in parts) for name in names}
    emit('summary', counts=counts, parts=parts)
    return int(any(part['counts']['failed'] or not part['counts']['tests'] for part in parts))


def main(recipe):
    cargo = (recipe['runner'] == 'cargo_test' or (recipe.get('command') or {}).get('argv', [])[:1] == ['cargo']
             or recipe['runner'] == 'mixed' and 'cargo_test' in mixed_parts(recipe['files']))
    if cargo and CARGO_SOURCES.is_file():
        prepared = os.environ.get('DEVDESK_PREPARED_CACHE_DIR')
        require_crates(Path('/work'), Path(prepared) if prepared else None)
        # As the prepared crates were compiled: no incremental state, no debug information.
        for name, value in {'CARGO_INCREMENTAL': '0', 'CARGO_PROFILE_DEV_DEBUG': '0'}.items():
            os.environ.setdefault(name, value)
        if prepared:
            restore_cargo_target(Path(prepared), os.environ)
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
    if recipe['runner'] == 'mixed':
        return run_mixed_tests(recipe['files'])
    if recipe['runner'] == 'cargo_test':
        counts = run_cargo_tests(recipe['files'])
        emit('summary', counts=counts)
        return int(bool(counts['failed']))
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
