#!/usr/bin/env python3
"""Run the four governance pilots and retain evidence for an exact source tree."""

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


ROOT = Path(__file__).resolve().parents[2]
PLAN = json.loads(Path(__file__).with_name('pilots.json').read_text())
SOURCE_PATHS = ('Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', 'crates', 'web', 'plugins',
                'kernel', 'permissions', 'schemas', 'sql', 'sdk', 'tests', 'scripts', '.github/workflows/quality-pilots.yml')
PROJECT_IMAGE = os.environ.get('DEVDESK_TEST_PROJECT_IMAGE', 'devdesk/project-tests:1')


def git(*args):
    return subprocess.check_output(['git', *args], cwd=ROOT)


def read_json(path):
    return json.loads(path.read_text())


def write_json(path, value):
    pending = path.with_suffix(f'.{os.getpid()}.tmp')
    pending.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n')
    pending.replace(path)


def source_identity(baseline):
    sha = hashlib.sha256()
    names = git('ls-files', '-z', '--cached', '--others', '--exclude-standard', '--', *SOURCE_PATHS)
    for name in sorted(set(names.split(b'\0')) - {b''}):
        path = ROOT / os.fsdecode(name)
        if path.is_file():
            sha.update(name + b'\0' + hashlib.sha256(path.read_bytes()).digest())
    return {'baseline': git('rev-parse', '--verify', f'{baseline}^{{commit}}').decode().strip(),
            'head': git('rev-parse', 'HEAD').decode().strip(), 'source_sha256': sha.hexdigest()}


def require_identity(output, baseline):
    identity = source_identity(baseline)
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


def evidence_counts(kind, log, browser_report):
    if kind == 'rust':
        rows = re.findall(r'^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;',
                          log, re.MULTILINE)
        return dict(zip(('passed', 'failed', 'skipped'), (sum(map(int, col)) for col in zip(*rows))))
    if kind == 'browser':
        if not browser_report.is_file():
            return {}
        stats = read_json(browser_report)['stats']
        return {'passed': stats['expected'], 'failed': stats['unexpected'], 'skipped': stats['skipped'],
                'flaky': stats['flaky']}
    if kind == 'node':
        rows = dict(re.findall(r'^[ℹ#] (pass|fail|skipped) (\d+)$', log, re.MULTILINE))
        return {name: int(rows[key]) for name, key in
                (('passed', 'pass'), ('failed', 'fail'), ('skipped', 'skipped')) if key in rows}
    return {}


def run_step(output, name, identity, retry=False):
    step = PLAN['steps'][name]
    result = output / 'steps' / f'{name}.json'
    result.parent.mkdir(exist_ok=True)
    if result.exists():
        previous = read_json(result)
        if previous['status'] == 'passed' or not retry:
            return previous
        attempt = previous['attempt'] + 1
    else:
        attempt = 1
    missing = [need for need in step.get('needs', [])
               if not (path := output / 'steps' / f'{need}.json').exists() or read_json(path)['status'] != 'passed']
    if missing:
        return {'id': name, 'status': 'not_run', 'reason': f"prerequisites: {', '.join(missing)}"}

    log_dir = output / 'logs'
    log_dir.mkdir(exist_ok=True)
    log = log_dir / f'{name}.{attempt}.log'
    browser = log_dir / f'{name}.{attempt}.playwright.json'
    command = [arg.replace('{out}', str(output)).replace('{python}', sys.executable) for arg in step['command']]
    env = os.environ.copy()
    if step['lane'] == 'rust':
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
    print(f'Running {name}', flush=True)
    try:
        with log.open('x') as stream:
            if step.get('docker'):
                env['DEVDESK_ACCEPTANCE_NODE_IMAGE'] = subprocess.check_output(
                    ['docker', 'image', 'inspect', PROJECT_IMAGE, '--format', '{{.Id}}'], cwd=ROOT,
                    text=True, stderr=stream).strip()
            process = subprocess.run(command, cwd=ROOT, env=env, stdout=stream,
                                     stderr=subprocess.STDOUT, timeout=3600)
            code = process.returncode
    except (OSError, subprocess.SubprocessError) as error:
        with log.open('a') as stream:
            stream.write(f'\n{error}\n')

    details = evidence_counts(step.get('evidence'), log.read_text(errors='replace'), browser)
    absent = [file for file in step.get('files', []) if not (output / file).is_file()]
    if code != 0:
        status = 'failed'
    elif source_identity(identity['baseline']) != identity:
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
              'log': log.relative_to(output).as_posix(), 'missing_evidence': absent}
    if browser.is_file():
        record['playwright'] = browser.relative_to(output).as_posix()
    write_json(log_dir / f'{name}.{attempt}.json', record)
    write_json(result, record)
    print(f'{name}: {status} ({record["duration_sec"]:.1f}s)', flush=True)
    return record


def aggregate(output, identity):
    records = {}
    for name in PLAN['steps']:
        path = output / 'steps' / f'{name}.json'
        value = read_json(path) if path.is_file() else {'id': name, 'status': 'not_run'}
        if value.get('source', identity) != identity:
            value = {**value, 'status': 'insufficient', 'reason': 'candidate mismatch'}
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
        if records[producer]['status'] == 'passed' and (output / name).is_file():
            data.setdefault('evidence', {})[name] = name
    write_json(output / 'report.json', data)
    lines = ['# Governance pilot evidence', '', f'Baseline `{identity["baseline"]}`', '',
             f'Source `{identity["source_sha256"]}`', '', '| Step | Status | Passed | Failed | Skipped | Log |',
             '|---|---|---:|---:|---:|---|']
    for name, value in records.items():
        counts = value.get('counts', {})
        log = f'[{name}]({value["log"]})' if 'log' in value else '—'
        lines.append(f'| {name} | {value["status"]} | {counts.get("passed", "—")} | '
                     f'{counts.get("failed", "—")} | {counts.get("skipped", "—")} | {log} |')
    lines.extend(['', '## Metrics', ''])
    for path in ('rust-production-coverage.json', 'web-coverage.json'):
        if path not in data.get('evidence', {}):
            continue
        lines.append(f'[{path}]({path})')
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


def lookup(key):
    return {name: {**item, 'scenarios': [scenario for scenario, rule in PLAN['scenarios'].items()
                                          if name in rule['modules']]}
            for name, item in PLAN['modules'].items()
            if key == name or key in item['entry'] or any(
                key.rstrip('/') == path.rstrip('/') or key.startswith(path.rstrip('/') + '/') for path in item['paths'])}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--output', type=Path)
    parser.add_argument('--baseline', default='HEAD')
    selector = parser.add_mutually_exclusive_group()
    selector.add_argument('--lane', action='append', choices=sorted({s['lane'] for s in PLAN['steps'].values()}))
    selector.add_argument('--module', choices=sorted(PLAN['modules']))
    selector.add_argument('--step', action='append', choices=list(PLAN['steps']))
    selector.add_argument('--lookup')
    selector.add_argument('--report', action='store_true')
    parser.add_argument('--retry', action='store_true', help='retain earlier logs while retrying failed checks')
    args = parser.parse_args()
    if args.lookup:
        result = lookup(args.lookup)
        print(json.dumps(result, ensure_ascii=False, indent=2))
        return 0 if result else 1
    if args.output is None:
        parser.error('--output is required')
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    identity = require_identity(output, args.baseline)
    if args.report:
        aggregate(output, identity)
        return 0
    if args.module:
        selected = set(PLAN['modules'][args.module]['checks'])
        outstanding = list(selected)
        while outstanding:
            for need in PLAN['steps'][outstanding.pop()].get('needs', []):
                if need not in selected:
                    selected.add(need)
                    outstanding.append(need)
    else:
        selected = set(args.step or (name for name, step in PLAN['steps'].items()
                                    if not args.lane or step['lane'] in args.lane))
    outcomes = [run_step(output, name, identity, args.retry) for name in PLAN['steps'] if name in selected]
    return 0 if all(row['status'] == 'passed' for row in outcomes) else 1


if __name__ == '__main__':
    raise SystemExit(main())
