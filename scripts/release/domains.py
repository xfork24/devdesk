#!/usr/bin/env python3
"""Resolve the release set, build an external domain source and verify signed or unsigned contents."""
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
RELEASE_DOMAINS = {name: item for name, item in DOMAINS.items() if 'repository' not in item}


def check(ok, message):
    if not ok:
        raise ValueError(message)


def run(*args):
    return subprocess.check_output(args, text=True).strip()


def external_checkout(name):
    item = DOMAINS[name]
    raw = os.environ.get('DEVDESK_REPORT_SOURCE')
    hint = f"Set DEVDESK_REPORT_SOURCE to an authorized Git checkout of {item['repository']} for {name}"
    check(raw and raw.strip(), hint)
    checkout = Path(raw).expanduser().resolve()
    check(checkout.is_dir(), f'Missing external domain repository for {name}: {checkout}. {hint}')
    return checkout


def external_head(checkout, name):
    try:
        ref = run('git', '-C', checkout, 'rev-parse', 'HEAD')
        raw = run('git', '-C', checkout, 'show', f'{ref}:domain.json')
    except subprocess.CalledProcessError as exc:
        raise ValueError(f'Invalid domain Git repository for {name}: {checkout}') from exc
    manifest = json.loads(raw)
    check(manifest.get('id') == name and isinstance(manifest.get('version'), str) and manifest['version'],
          f'Unexpected domain manifest in {checkout}: {name}')
    return ref, manifest['version']


def version(name):
    item = DOMAINS[name]
    if 'repository' in item:
        return external_head(external_checkout(name), name)[1]
    return item.get('version') or run(sys.executable, ROOT / item['builder'], '--version')


def source(name):
    item = DOMAINS[name]
    if 'repository' in item:
        ref, ver = external_head(external_checkout(name), name)
        return {'repository': item['repository'], 'builder': item['builder'], 'version': ver, 'commit': ref}
    return dict(item, version=version(name), repository=os.environ.get('GITHUB_REPOSITORY', 'xfork24/devdesk'),
                commit=os.environ.get('GITHUB_SHA') or run('git', '-C', ROOT, 'rev-parse', 'HEAD'))


def archive_name(name, ver=None):
    return f'{name}-{ver or version(name)}.zip'


def payload(path, name, expected_version=None):
    """Never hash domain.sig.json. The release signature is added after independent comparison."""
    digest = hashlib.sha256()
    with ZipFile(path) as archive:
        manifest = json.loads(archive.read('manifest.json'))
        ver = expected_version if expected_version is not None else version(name)
        check((manifest['id'], manifest['version']) == (name, ver), f'Wrong domain or version: {path}')
        files = set(manifest['files']) | {'manifest.json'}
        check(len(archive.namelist()) == len(set(archive.namelist())) and
              set(archive.namelist()) - {'domain.sig.json'} == files, f'Unexpected files: {path}')
        for key in sorted(files):
            value = archive.read(key)
            sha = hashlib.sha256(value).hexdigest()
            check(key == 'manifest.json' or manifest['files'][key] == sha, f'Invalid digest: {path} {key}')
            digest.update(f'{key}\0{len(value)}\0{sha}\n'.encode())
    return digest.hexdigest()


def build_external(name, output, expected_version=None):
    item = DOMAINS[name]
    checkout = external_checkout(name)
    ref, ver = external_head(checkout, name)
    check(not expected_version or ver == expected_version, 'Source version changed before export')
    # Never package ignored build results, local edits or an untracked ZIP from the supplied directory.
    with tempfile.TemporaryDirectory(prefix='devdesk-release-source-') as directory:
        project = Path(directory) / 'source'
        tar = Path(directory) / 'source.tar'
        subprocess.run(['git', '-C', checkout, 'archive', ref, '--output', tar], check=True)
        with tarfile.open(tar) as stream:
            stream.extractall(project, filter='data')
        manifest = json.loads((project / 'domain.json').read_text())
        check((manifest['id'], manifest['version']) == (name, ver), 'Invalid domain manifest')
        sdk = Path(os.environ.get('DEVDESK_SDK') or ROOT / 'sdk/domain').resolve()
        env = {**os.environ, 'DEVDESK_SDK': str(sdk), 'DEVDESK_PYTHON': sys.executable}
        subprocess.run(['bash', project / item['builder']], env=env, cwd=project, check=True)
        built = project / 'dist' / archive_name(name, ver)
        digest = payload(built, name, ver)
        shutil.copyfile(built, output)
        # Keep the exact revision exported above, even when HEAD moves during the build.
        record = dict(repository=item['repository'], builder=item['builder'], version=ver,
                      commit=ref, payload_sha256=digest)
        output.with_suffix('.zip.source.json').write_text(json.dumps(record, indent=2) + '\n')


def verify(directory, include_external=False):
    domains = DOMAINS if include_external else RELEASE_DOMAINS
    actual = {p.name for p in directory.glob('*.zip')}
    resolved = {}
    for name, item in domains.items():
        if 'repository' in item:
            matches = sorted(directory.glob(f'{name}-*.zip'))
            if len(matches) == 1:
                resolved[name] = matches[0]
        else:
            resolved[name] = directory / archive_name(name)
    expected = {path.name for path in resolved.values()}
    check(len(resolved) == len(domains) and actual == expected,
          f'Release domain set mismatch: {sorted(actual ^ expected)}')
    records = {}
    for name, item in domains.items():
        path = resolved[name]
        receipt = json.loads(path.with_suffix('.zip.source.json').read_text())
        if 'repository' in item:
            with ZipFile(path) as archive:
                ver = json.loads(archive.read('manifest.json'))['version']
            check(path.name == archive_name(name, ver), f'Wrong domain or version: {path}')
            commit = receipt.get('commit')
            check(isinstance(commit, str) and re.fullmatch('[a-f0-9]{40}', commit),
                  f'Stale package source or content: {name}')
            record = {
                'repository': item['repository'],
                'builder': item['builder'],
                'version': ver,
                'commit': commit,
                'payload_sha256': payload(path, name, ver),
            }
        else:
            record = dict(source(name), payload_sha256=payload(path, name))
        check(receipt == record, f'Stale package source or content: {name}')
        records[name] = record
    return records


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['list', 'version', 'build', 'record', 'verify'])
    parser.add_argument('path', nargs='?', type=Path)
    parser.add_argument('--expected-version')
    parser.add_argument('--name', choices=DOMAINS)
    parser.add_argument('--include-external', action='store_true',
                        help='include separately maintained domains when listing or verifying')
    args = parser.parse_args()
    if args.action == 'list':
        print(*(DOMAINS if args.include_external else RELEASE_DOMAINS), sep='\n')
    elif args.action == 'version':
        print(version(args.name))
    elif args.action == 'verify':
        print(json.dumps(verify(args.path, args.include_external), indent=2))
    elif args.action == 'build':
        build_external(args.name, args.path, args.expected_version)
    else:
        check(args.name in RELEASE_DOMAINS, 'External source receipts must be created by the build')
        record = dict(source(args.name), payload_sha256=payload(args.path, args.name))
        args.path.with_suffix('.zip.source.json').write_text(json.dumps(record, indent=2) + '\n')


if __name__ == '__main__':
    main()
