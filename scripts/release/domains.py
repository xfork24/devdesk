#!/usr/bin/env python3
"""Resolve the release set, build a pinned external source and verify signed or unsigned contents."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[2]
DOMAINS = json.loads(Path(__file__).with_suffix('.json').read_text())


def check(ok, message):
    if not ok:
        raise ValueError(message)


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def version(name):
    item = DOMAINS[name]
    return item.get('version') or run(sys.executable, ROOT / item['builder'], '--version')


def source(name):
    item = DOMAINS[name]
    if 'repository' in item:
        return item
    return dict(item, version=version(name), repository=os.environ.get('GITHUB_REPOSITORY', 'xfork24/devdesk'),
                commit=os.environ.get('GITHUB_SHA') or run('git', '-C', ROOT, 'rev-parse', 'HEAD'))


def archive_name(name):
    return f'{name}-{version(name)}.zip'


def payload(path, name):
    """Never hash domain.sig.json. The release signature is added after independent comparison."""
    digest = hashlib.sha256()
    with ZipFile(path) as archive:
        manifest = json.loads(archive.read('manifest.json'))
        check((manifest['id'], manifest['version']) == (name, version(name)), f'Wrong domain or version: {path}')
        files = set(manifest['files']) | {'manifest.json'}
        check(len(archive.namelist()) == len(set(archive.namelist())) and
              set(archive.namelist()) - {'domain.sig.json'} == files, f'Unexpected files: {path}')
        for key in sorted(files):
            value = archive.read(key)
            sha = hashlib.sha256(value).hexdigest()
            check(key == 'manifest.json' or manifest['files'][key] == sha, f'Invalid digest: {path} {key}')
            digest.update(f'{key}\0{len(value)}\0{sha}\n'.encode())
    actual = digest.hexdigest()
    check(DOMAINS[name].get('payload_sha256', actual) == actual, f'Unexpected locked content: {name}')
    return actual


def build_external(name, output):
    item = DOMAINS[name]
    ref = item['commit']
    check(re.fullmatch('[a-f0-9]{40}', ref), 'A full Git commit is required')
    location = os.environ.get('DEVDESK_REPORT_SOURCE')
    check(location, 'Set DEVDESK_REPORT_SOURCE to a checkout of ' + item['repository'] + '@' + ref)
    checkout = Path(location).resolve()
    check(run('git', '-C', checkout, 'rev-parse', 'HEAD') == ref, 'Unexpected domain Git commit: ' + name)
    # Never package ignored build results, local edits or an untracked ZIP from the supplied directory.
    with tempfile.TemporaryDirectory(prefix='devdesk-release-source-') as directory:
        project = Path(directory) / 'source'
        tar = Path(directory) / 'source.tar'
        subprocess.run(['git', '-C', checkout, 'archive', ref, '--output', tar], check=True)
        with tarfile.open(tar) as stream:
            stream.extractall(project, filter='data')
        manifest = json.loads((project / 'domain.json').read_text())
        check((manifest['id'], manifest['version']) == (name, item['version']), 'Invalid pinned manifest')
        sdk = Path(os.environ.get('DEVDESK_SDK') or ROOT / 'sdk/domain').resolve()
        env = {**os.environ, 'DEVDESK_SDK': str(sdk), 'DEVDESK_PYTHON': sys.executable}
        subprocess.run(['bash', project / item['builder']], env=env, cwd=project, check=True)
        built = project / 'dist' / archive_name(name)
        payload(built, name)
        shutil.copyfile(built, output)


def verify(directory):
    expected = {archive_name(name) for name in DOMAINS}
    actual = {p.name for p in directory.glob('*.zip')}
    check(actual == expected, f'Release domain set mismatch: {sorted(actual ^ expected)}')
    records = {}
    for name in DOMAINS:
        path = directory / archive_name(name)
        record = dict(source(name), payload_sha256=payload(path, name))
        check(json.loads(path.with_suffix('.zip.source.json').read_text()) == record,
              f'Stale package source or content: {name}')
        records[name] = record
    return records


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['list', 'build', 'record', 'verify'])
    parser.add_argument('path', nargs='?', type=Path)
    parser.add_argument('--name', choices=DOMAINS)
    args = parser.parse_args()
    if args.action == 'list':
        print(*DOMAINS, sep='\n')
    elif args.action == 'verify':
        print(json.dumps(verify(args.path), indent=2))
    elif args.action == 'build':
        build_external(args.name, args.path)
    else:
        record = dict(source(args.name), payload_sha256=payload(args.path, args.name))
        args.path.with_suffix('.zip.source.json').write_text(json.dumps(record, indent=2) + '\n')


if __name__ == '__main__':
    main()
