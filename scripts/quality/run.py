#!/usr/bin/env python3
"""Select and run governance checks and retain evidence for an exact source tree."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import subprocess
import sys
import time

from impact import PLAN, ROOT, closure, git, lookup, module_inventory, selection

SOURCE_PATHS = ('Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'crates', 'web', 'plugins',
                'kernel', 'permissions', 'schemas', 'sql', 'sdk', 'tests', 'scripts', '.github')
PROJECT_IMAGE = os.environ.get('DEVDESK_TEST_PROJECT_IMAGE', 'devdesk/project-tests:1')


def read_json(path):
    return json.loads(path.read_text())


def write_json(path, value):
    pending = path.with_suffix(f'.{os.getpid()}.tmp')
    pending.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n')
    pending.replace(path)


def source_identity(baseline, profile="full"):
    sha = hashlib.sha256()
    names = git('ls-files', '-z', '--cached', '--others', '--exclude-standard', '--', *SOURCE_PATHS)
    for name in sorted(set(names.split(b'\0')) - {b''}):
        path = ROOT / os.fsdecode(name)
        if path.is_file():
            sha.update(name + b'\0' + hashlib.sha256(path.read_bytes()).digest())
    return {'profile': profile, 'baseline': git('rev-parse', '--verify', '--end-of-options', f'{baseline}^{{commit}}').decode().strip(),
            'head': git('rev-parse', 'HEAD').decode().strip(), 'source_sha256': sha.hexdigest()}


def require_identity(output, baseline, profile="full"):
    identity = source_identity(baseline, profile)
    path = output / 'identity.json'
    if path.exists():
        if read_json(path)['source'] != identity:
            raise ValueError('Evidence directory belongs to different source inputs. Use a new --output.')
    else:
        try:
            with path.open('x') as stream:
                json.dump({'source': identity, 'environment': platform.platform(),
                           'python': platform.python_version()}, stream, indent=2)
        except FileExistsError:
            if read_json(path)['source'] != identity:
                raise ValueError('Evidence directory belongs to a different candidate') from None
    return identity


def passed_specs(suites):
    for suite in suites:
        yield from passed_specs(suite.get('suites', []))
        for spec in suite.get('specs', []):
            for test in spec['tests']:
                if (test['status'] == 'expected' and test['expectedStatus'] == 'passed'
                        and [r['status'] for r in test['results']] == ['passed']):
                    yield spec['title']


def evidence_counts(step, log, browser_report):
    kind = step.get('evidence')
    if kind == 'unittest':
        passed = re.search(r'^Ran (\d+) tests? in [^\n]+\n\nOK$', log, re.MULTILINE)
        return {'passed': int(passed[1])} if passed else {}
    if kind == 'rust':
        rows = re.findall(r'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;',
                          log, re.MULTILINE)
        counts = dict(zip(('passed', 'failed', 'skipped'), (sum(map(int, col)) for col in zip(*rows))))
        names = {name.split('::')[-1] for name in re.findall(r'^test (\S+) \.\.\. ok$', log, re.MULTILINE)}
    elif kind == 'browser':
        try:
            report = read_json(browser_report)
            stats = report['stats']
            counts = {'passed': stats['expected'], 'failed': stats['unexpected'],
                      'skipped': stats['skipped'], 'flaky': stats['flaky']}
            names = set(passed_specs(report['suites']))
        except (OSError, ValueError, KeyError, TypeError, AttributeError):
            return {}
    elif kind == 'node':
        rows = dict(re.findall(r'^[ℹ#] (pass|fail|skipped) (\d+)$', log, re.MULTILINE))
        counts = {name: int(rows[key]) for name, key in
                  (('passed', 'pass'), ('failed', 'fail'), ('skipped', 'skipped')) if key in rows}
        # Keep the full TAP title. A "# SKIP" or "# TODO" suffix must not match a required pass.
        names = set(re.findall(r'^ok \d+ - (.+)$', log, re.MULTILINE))
    else:
        return {}
    if required := step.get('required_names'):
        counts['missing_tests'] = sorted(set(required) - names)
    return counts


def command_for(step, output, profile):
    command = [arg.replace('{out}', str(output)).replace('{python}', sys.executable) for arg in step['command']]
    if profile == 'pr' and command[:3] == ['cargo', 'llvm-cov', '--no-report']:
        return ['cargo', 'test', *command[3:]]
    return command


def digest(path):
    if not path.is_file() or not path.stat().st_size:
        return None
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def verified(output, name, identity):
    path = output / 'steps' / f'{name}.json'
    if not path.is_file():
        return {'id': name, 'status': 'not_run'}
    step = PLAN['steps'][name]
    row = read_json(path)

    def invalid(reason):
        return {'id': name, 'status': 'insufficient', 'reason': reason}

    if row.get('id') != name or row.get('source') != identity:
        return invalid('candidate mismatch')
    attempt = row.get('attempt')
    if not isinstance(attempt, int) or attempt < 1:
        return invalid('missing attempt')
    history = []
    for i in range(1, attempt + 1):
        meta = output / 'logs' / f'{name}.{i}.json'
        if not meta.is_file():
            return invalid('missing attempt history')
        prior = read_json(meta)
        log = f'logs/{name}.{i}.log'
        if (prior.get('source') != identity or prior.get('id') != name or prior.get('attempt') != i
                or prior.get('command') != command_for(step, output, identity['profile'])
                or prior.get('log') != log or not prior.get('log_sha256')
                or digest(output / log) != prior['log_sha256']):
            return invalid('missing or inconsistent log or command')
        history.append({'attempt': i, 'log': log, 'status': prior['status']})
    if prior != row:
        return invalid('step summary differs from attempt')
    if row['status'] == 'passed':
        files = step.get('files', [])
        if step.get('evidence') == 'browser':
            files = [*files, f'logs/{name}.{attempt}.playwright.json']
        if any(not row.get('files', {}).get(file) or digest(output / file) != row['files'][file]
               for file in files):
            return invalid('missing or changed evidence file')
        text = (output / log).read_text(errors='replace')
        counts = evidence_counts(step, text, output / f'logs/{name}.{attempt}.playwright.json')
        if (not text.strip() or row.get('exit_code') != 0 or row.get('missing_evidence') != []
                or counts != row.get('counts') or counts.get('failed') or counts.get('flaky')
                or counts.get('missing_tests') or counts.get('passed', 0) < step.get('minimum', 0)):
            return invalid('failed or insufficient execution')
    return {**row, 'history': history}


def run_step(output, name, identity, retry=False):
    step = PLAN['steps'][name]
    result = output / 'steps' / f'{name}.json'
    result.parent.mkdir(exist_ok=True)
    if result.exists():
        previous = verified(output, name, identity)
        if previous['status'] == 'passed' or not retry or 'attempt' not in previous:
            return previous
        attempt = previous['attempt'] + 1
    else:
        attempt = 1
    missing = [need for need in step.get('needs', [])
               if verified(output, need, identity)['status'] != 'passed']
    if missing:
        return {'id': name, 'status': 'not_run', 'reason': f"prerequisites: {', '.join(missing)}"}

    log_dir = output / 'logs'
    log_dir.mkdir(exist_ok=True)
    log = log_dir / f'{name}.{attempt}.log'
    browser = log_dir / f'{name}.{attempt}.playwright.json'
    command = command_for(step, output, identity['profile'])
    env = os.environ.copy()
    if step['lane'] == 'rust' and identity['profile'] != 'pr':
        env.update(CARGO_TARGET_DIR=str(output / 'rust-target'), CARGO_PROFILE_DEV_DEBUG='0',
                   CARGO_PROFILE_TEST_DEBUG='0')
    if name == 'node-delivery':
        env['NODE_V8_COVERAGE'] = str(output / 'node-v8')
    if step.get('evidence') == 'browser':
        env.update(DEVDESK_E2E_PROFILE='release', PLAYWRIGHT_JSON_OUTPUT_FILE=str(browser))
        if step['lane'] == 'web':
            env['DEVDESK_QUALITY_COVERAGE'] = str(output / 'artifacts')
    if name == 'release-navigation':
        env['DEVDESK_QUALITY_NAVIGATION'] = str(output / 'navigation.json')

    begin = time.monotonic()
    code = None
    timed_out = False
    print(f'Running {name}', flush=True)
    try:
        with log.open('x') as stream:
            if step.get('docker'):
                image = subprocess.check_output(
                    ['docker', 'image', 'inspect', PROJECT_IMAGE, '--format', '{{.Id}}'], cwd=ROOT,
                    text=True, stderr=stream).strip()
                if not re.fullmatch(r'sha256:[0-9a-f]{64}', image):
                    raise OSError('Docker did not return an immutable image ID')
                print(f'Project test image {image}', file=stream, flush=True)
                if name == 'docker-command-tests':
                    # Only this runner suite uses the project image in both test slots.
                    env.update(DEVDESK_TEST_CODEX_IMAGE=image, DEVDESK_TEST_PROJECT_IMAGE=image,
                               DEVDESK_PREFLIGHT_REVISION=identity['head'])
                    env.pop('DEVDESK_PREFLIGHT_CONFIGURATION', None)
                else:
                    env['DEVDESK_ACCEPTANCE_NODE_IMAGE'] = image
            process = subprocess.run(command, cwd=ROOT, env=env, stdout=stream,
                                     stderr=subprocess.STDOUT, timeout=step.get('timeout_sec', 3600))
            code = process.returncode
    except (OSError, subprocess.SubprocessError) as error:
        timed_out = isinstance(error, subprocess.TimeoutExpired)
        with log.open('a') as stream:
            stream.write(f'\n{error}\n')

    text = log.read_text(errors='replace')
    details = evidence_counts(step, text, browser)
    files = {file: digest(output / file) for file in step.get('files', [])}
    if step.get('evidence') == 'browser':
        files[browser.relative_to(output).as_posix()] = digest(browser)
    absent = [file for file, sha in files.items() if not sha]
    absent.extend(details.get('missing_tests', []))
    if not text.strip():
        absent.append('empty log')
    if timed_out:
        status = 'timeout'
    elif code != 0:
        status = 'failed'
    elif source_identity(identity['baseline'], identity['profile']) != identity:
        status = 'insufficient'
        absent.append('source changed during execution')
    elif absent or details.get('passed', 0) < step.get('minimum', 0):
        status = 'insufficient'
    elif details.get('failed') or details.get('flaky'):
        status = 'failed'
    else:
        status = 'passed'
    record = {'id': name, 'status': status, 'source': identity, 'attempt': attempt, 'exit_code': code,
              'duration_sec': round(time.monotonic() - begin, 3), 'counts': details, 'command': command,
              'log': log.relative_to(output).as_posix(), 'log_sha256': digest(log), 'files': files,
              'missing_evidence': absent}
    if browser.is_file():
        record['playwright'] = browser.relative_to(output).as_posix()
    write_json(log_dir / f'{name}.{attempt}.json', record)
    write_json(result, record)
    print(f'{name}: {status} ({record["duration_sec"]:.1f}s)', flush=True)
    return record


def coverage_warning(path, value):
    covered, lines = PLAN['coverage_baseline'][path]
    groups = value['groups']
    rows = [groups['total']] if path.startswith('rust-') else [groups[k] for k in ('L0-Web', 'L2-Web', 'L2-Worker')]
    now = {k: sum(r[k] for r in rows) for k in ('covered', 'lines')}
    if not (0 < now['covered'] <= now['lines']) or any(
            sum(r[k] for r in value['files'].values()) != now[k] for k in now):
        raise ValueError(f'invalid coverage totals in {path}')
    return {**now, 'baseline_covered': covered, 'baseline_lines': lines,
            'regressed': now['covered'] * lines < covered * now['lines']}


def aggregate(output, identity, required=None):
    records = {}
    required = list(PLAN['steps'] if required is None else required)
    for name, step in PLAN['steps'].items():
        value = verified(output, name, identity)
        if value['status'] == 'passed' and any(records[need]['status'] != 'passed' for need in step.get('needs', [])):
            value = {**value, 'status': 'insufficient', 'reason': 'prerequisite mismatch'}
        records[name] = value

    def summarize(items, key):
        return {name: {**item, 'status': (
            'passed' if all(records[test]['status'] == 'passed' for test in item[key]) else 'incomplete')}
            for name, item in items.items()}

    data = {'identity': read_json(output / 'identity.json'), 'steps': records,
            'scenarios': summarize(PLAN['scenarios'], 'checks'), 'modules': summarize(PLAN['modules'], 'checks')}
    for name, producer in {'rust-production-coverage.json': 'rust-production-coverage', 'web-coverage.json': 'web-coverage',
                           'dependencies.json': 'p2-dependencies', 'handoffs/summary.json': 'release-handoffs',
                           'navigation.json': 'release-navigation', 'artifacts/identity.json': 'build-artifacts',
                           'pure-host.json': 'pure-host-self-check'}.items():
        if records.get(producer, {}).get('status') == 'passed' and (output / name).is_file():
            data.setdefault('evidence', {})[name] = name
    data['required'] = required
    data['passed'] = bool(required) and all(records[name]['status'] == 'passed' for name in required)
    data['retried'] = [name for name in required if records[name].get('attempt', 0) > 1]
    data['coverage'] = {path: coverage_warning(path, read_json(output / path))
                        for path in PLAN['coverage_baseline'] if path in data.get('evidence', {})}
    write_json(output / 'report.json', data)
    lines = ['# Governance evidence', '', f'Candidate {identity["head"]} ({identity["profile"]})',
             f'Passed {data["passed"]} | Required {len(required)} | Retried {len(data["retried"])}', '', f'Baseline `{identity["baseline"]}`', '',
             f'Source `{identity["source_sha256"]}`', '', '| Step | Status | Passed | Failed | Skipped | Log |',
             '|---|---|---:|---:|---:|---|']
    for name, value in records.items():
        counts = value.get('counts', {})
        log = f'[{name}]({value["log"]})' if 'log' in value else '—'
        lines.append(f'| {name} | {value["status"]} | {counts.get("passed", "—")} | '
                     f'{counts.get("failed", "—")} | {counts.get("skipped", "—")} | {log} |')
        for attempt in value.get('history', [])[:-1]:
            lines.append(f'| {name} #{attempt["attempt"]} | {attempt["status"]} | — | — | — | [first results]({attempt["log"]}) |')
    lines.extend(['', '## Metrics', ''])
    for path in ('rust-production-coverage.json', 'web-coverage.json'):
        if path not in data.get('evidence', {}):
            continue
        lines.append(f'[{path}]({path})')
        trend = data['coverage'][path]
        if trend['regressed']:
            lines.append(f'**Coverage regression** against {trend["baseline_covered"]}/{trend["baseline_lines"]}')
        for scope, row in read_json(output / path)['groups'].items():
            rate = f"{row['covered'] * 100 / row['lines']:.2f}%" if row['lines'] else '—'
            lines.append(f'- {scope} — {row["covered"]}/{row["lines"]} lines ({rate})')
        lines.append('')
    for path in ('dependencies.json', 'handoffs/summary.json', 'navigation.json', 'pure-host.json'):
        if path in data.get('evidence', {}):
            lines.append(f'- [{path}]({path})')
    lines.extend(['', '## Scenarios', ''])
    lines.extend(f'- {item["title"]} — {item["status"]}' for item in data['scenarios'].values())
    lines.extend(['', '## Independent module acceptance', ''])
    lines.extend(f'- `{name}` — {item["status"]}' for name, item in data['modules'].items())
    (output / 'report.md').write_text('\n'.join(lines) + '\n')
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--baseline', default='HEAD')
    parser.add_argument('--pr', metavar='BASE', help='quick checks for changes since the PR base')
    selector = parser.add_mutually_exclusive_group()
    selector.add_argument('--lane', action='append', choices=sorted({s['lane'] for s in PLAN['steps'].values()}))
    selector.add_argument('--module', choices=sorted(PLAN['modules']))
    selector.add_argument('--step', action='append', choices=list(PLAN['steps']))
    selector.add_argument('--lookup')
    selector.add_argument('--inventory', action='store_true')
    selector.add_argument('--impact', nargs='+', metavar='PATH_OR_ENTRY')
    selector.add_argument('--report', action='store_true')
    parser.add_argument('--retry', action='store_true', help='retain earlier logs while retrying failed checks')
    args = parser.parse_args()
    if args.lookup or args.inventory or args.impact:
        result = module_inventory() if args.inventory else (
            selection(args.impact) if args.impact else lookup(args.lookup))
        print(json.dumps(result, ensure_ascii=False, indent=2))
        return 0 if result and not result.get("violations") else 1
    if args.output is None:
        parser.error('--output is required')
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    identity = require_identity(output, args.pr or args.baseline, 'pr' if args.pr else 'full')
    required = None
    if args.pr:
        if args.lane or args.step or args.module:
            parser.error('--pr cannot be narrowed with --lane, --step or --module')
        names = git('diff', '--no-renames', '--name-only', '-z', identity['baseline'], 'HEAD').decode().split('\0')
        impact = selection(filter(None, names))
        required = [name for name, step in PLAN['steps'].items()
                    if step['lane'] == 'static' or (name in impact['checks'] and
                    step.get('evidence') in ('node', 'rust') and not (step.get('docker') or step.get('needs')))]
        write_json(output / 'selection.json', {**impact, 'source': identity, 'quick': required})
    if args.report:
        return int(not aggregate(output, identity, required)['passed'])
    if args.pr:
        selected = required
    elif args.module:
        selected = closure(PLAN['modules'][args.module]['checks'])
    else:
        selected = set(args.step or (name for name, step in PLAN['steps'].items()
                                    if not args.lane or step['lane'] in args.lane))
    outcomes = [run_step(output, name, identity, args.retry) for name in PLAN['steps'] if name in selected]
    return 0 if all(row['status'] == 'passed' for row in outcomes) else 1


if __name__ == '__main__':
    raise SystemExit(main())
