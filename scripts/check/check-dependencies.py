#!/usr/bin/env python3
"""Apply release advisory criteria to the Rust, Node and Python lockfiles."""

import ast
from datetime import date, timedelta, timezone, datetime
import json
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[2]
TODAY = datetime.now(timezone.utc).date()
LOCKS = ('web', 'plugins/software-development/web')
PILLOW_IMAGE_MATH = ('python', 'pillow', '13.0.0', 'CVE-2026-137940')


def report(command, root=ROOT):
    result = subprocess.run(command, cwd=root, capture_output=True, text=True, timeout=180)
    try:
        payload = json.loads(result.stdout)
    except ValueError as error:
        raise SystemExit(f'{command[0]} audit unavailable in {root.relative_to(ROOT)}: {result.stderr.strip()}') from error
    if result.returncode not in (0, 1) or payload.get('error'):
        raise SystemExit(f'{command[0]} audit failed in {root.relative_to(ROOT)}: {result.stderr.strip()}')
    return payload, result.returncode


def rust_findings():
    data, status = report(['cargo', 'audit', '--json'])
    vulnerabilities = data['vulnerabilities']['list']
    if status and not vulnerabilities:
        raise SystemExit('RustSec returned failure without advisory data')
    for vulnerability in vulnerabilities:
        p = vulnerability['package']
        yield ('rust', p['name'], p['version'], vulnerability['advisory']['id'])
    for kind, warnings in data['warnings'].items():
        for warning in warnings:
            p = warning['package']
            print(f'RustSec {kind}: {p["name"]}@{p["version"]}')


def node_findings():
    for directory in LOCKS:
        data, status = report([
            'npm', 'audit', '--json', '--audit-level=high', '--registry=https://registry.npmjs.org/',
            '--fetch-retries=1', '--fetch-timeout=20000',
        ], ROOT / directory)
        counts = data['metadata']['vulnerabilities']
        lock = json.loads((ROOT / directory / 'package-lock.json').read_text())['packages']
        findings = set()
        for vulnerability in data['vulnerabilities'].values():
            versions = {lock[node]['version'] for node in vulnerability['nodes']}
            for advisory in vulnerability['via']:
                if isinstance(advisory, dict) and advisory['severity'] in ('high', 'critical'):
                    for version in versions:
                        findings.add((directory, vulnerability['name'], version, str(advisory['source'])))
        print(f'{directory}: {counts}')
        if (status or counts['high'] or counts['critical']) and not findings:
            raise SystemExit(f'npm audit failed without high/critical advisory data in {directory}')
        yield from findings


def python_findings():
    data, status = report([
        'pip-audit', '--disable-pip', '--no-deps', '--require-hashes',
        '--requirement', 'scripts/check/requirements.txt',
        # The no-pip parser does not traverse nested -r constraints.
        '--requirement', 'sdk/domain/lib/materials/requirements.txt', '--format', 'json',
    ])
    findings = []
    for package in data['dependencies']:
        if 'skip_reason' in package:
            raise SystemExit(f'pip-audit skipped {package["name"]}: {package["skip_reason"]}')
        for vulnerability in package['vulns']:
            findings.append(('python', package['name'], package['version'], vulnerability['id']))
    if status and not findings:
        raise SystemExit('pip-audit returned failure without advisory data')
    return findings


def exceptions():
    result = {}
    for rule in json.loads((ROOT / 'scripts/check/dependency-audit-exceptions.json').read_text()):
        key = tuple(rule[field] for field in ('source', 'package', 'version', 'advisory'))
        expiry = date.fromisoformat(rule['expires'])
        if key in result or not rule['owner'].strip() or not rule['reason'].strip():
            raise SystemExit(f'Invalid or duplicate dependency exception: {key}')
        if not TODAY < expiry <= TODAY + timedelta(days=90):
            raise SystemExit(f'Dependency exception expired or exceeds 90 days: {key} ({expiry})')
        if key == PILLOW_IMAGE_MATH:
            material_sources = (
                *ROOT.glob('sdk/domain/lib/materials/*.py'),
                *ROOT.glob('extensions/material-document/extension/**/*.py'),
            )
            for path in material_sources:
                tree = ast.parse(path.read_text(), filename=str(path))
                if any(isinstance(node, (ast.Name, ast.alias, ast.Attribute, ast.Constant))
                       and any(name in ast.unparse(node) for name in ('ImageMath', '_imagingmath'))
                       for node in ast.walk(tree)):
                    raise SystemExit(f'{PILLOW_IMAGE_MATH} is reachable in {path.relative_to(ROOT)}')
        result[key] = expiry
    return result


def main():
    allowed = exceptions()
    findings = set(rust_findings()) | set(node_findings()) | set(python_findings())
    unexpected = findings - allowed.keys()
    for item in sorted(findings):
        print(f'{" / ".join(item)} — ' + (f'exception until {allowed[item]}' if item in allowed else 'BLOCKED'))
    if unexpected:
        raise SystemExit(f'Dependency audit blocked by {len(unexpected)} advisories')
    print('Dependency audit passed')


if __name__ == '__main__':
    main()
