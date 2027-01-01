#!/usr/bin/env python3
"""Prepare the locked dependencies of a project for the offline sandbox.

python3 scripts/dev/prepare-cargo-cache.py OUTPUT CARGO_LOCK...
python3 scripts/dev/prepare-cargo-cache.py OUTPUT --compile IMAGE PROJECT test --workspace
python3 scripts/dev/prepare-cargo-cache.py OUTPUT --wheels IMAGE REQUIREMENTS...

OUTPUT is the directory named by DEVDESK_PREPARED_DEPENDENCY_CACHE. Its `cargo/` becomes a local
registry with exactly the locked crates: taken from this machine's Cargo cache or downloaded
from crates.io, and checked against the checksum in the lock. Other files named by an existing
manifest.json are kept. The digest printed last is DEVDESK_PREPARED_DEPENDENCY_CACHE_SHA256.

The second form compiles those crates once for the cargo command of PROJECT, in the sandbox IMAGE,
so that tests do not each start from nothing. It sees the manifests of the project but none of its
code, and its result is part of the same read-only set.

The third form downloads the wheels of hash-locked requirements files for the Python of the sandbox
IMAGE into `pip/`, where pip finds them without an index.
"""
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib
import urllib.request

TARGET = 'cargo-target.tar'
REGISTRY = 'registry+https://github.com/rust-lang/crates.io-index'


def digest(data):
    return hashlib.sha256(data).hexdigest()


def download(url):
    request = urllib.request.Request(url, headers={'User-Agent': 'cargo-cache-preparation'})
    with urllib.request.urlopen(request, timeout=60) as response:
        return response.read()


def locked(path):
    """The crates.io packages of a lock file. Any other source cannot be prepared."""
    packages = []
    for package in tomllib.loads(Path(path).read_text())['package']:
        source = package.get('source')
        if source is None:
            continue
        if source != REGISTRY or 'checksum' not in package:
            raise SystemExit(f'{path}: {package["name"]} comes from {source}, only crates.io is supported')
        packages.append((package['name'], package['version'], package['checksum']))
    return packages


def index_path(name):
    name = name.lower()
    if len(name) < 3:
        return f'{len(name)}/{name}'
    return f'3/{name[0]}/{name}' if len(name) == 3 else f'{name[:2]}/{name[2:4]}/{name}'


def crate(name, version, checksum):
    file = f'{name}-{version}.crate'
    home = Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo'))
    for found in home.glob(f'registry/cache/*/{file}'):
        data = found.read_bytes()
        if digest(data) == checksum:
            return data
    data = download(f'https://static.crates.io/crates/{name}/{file}')
    if digest(data) != checksum:
        raise SystemExit(f'{file} does not match the checksum in the lock')
    return data


def index(name, wanted):
    """The published index lines of the wanted versions ({version: checksum})."""
    lines = [line for line in download(f'https://index.crates.io/{index_path(name)}').decode().splitlines()
             if wanted.get(json.loads(line)['vers']) == json.loads(line)['cksum']]
    if len(lines) != len(wanted):
        raise SystemExit(f'the index of {name} lacks a locked version')
    return ('\n'.join(lines) + '\n').encode()


def prepare(locks):
    packages = sorted({package for lock in locks for package in locked(lock)})
    versions = {}
    for name, version, checksum in packages:
        versions.setdefault(name, {})[version] = checksum
    with ThreadPoolExecutor(16) as pool:
        crates = pool.map(lambda p: (f'cargo/{p[0]}-{p[1]}.crate', crate(*p)), packages)
        entries = pool.map(lambda p: (f'cargo/index/{index_path(p[0])}', index(*p)), versions.items())
        files = dict([*crates, *entries])
    return len(packages), files


def skeleton(project, files, output):
    """The workspace without its code. Its Cargo configuration stays out too, it can name programs to run."""
    for file in files:
        path = output / file
        if path.name in ('Cargo.toml', 'Cargo.lock'):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes((project / file).read_bytes())
        elif path.suffix == '.rs':
            path.parent.mkdir(parents=True, exist_ok=True)
            # A library has no use for `main`, and a caller may turn warnings into errors.
            path.write_text('#![allow(dead_code)]\nfn main() {}\n')


# Runs in the sandbox image, in the skeleton. The crates of the project itself are removed again:
# only their names would tell them from the real ones.
BUILD = """
import json, os, subprocess, sys, tarfile
out, arguments = sys.argv[1], sys.argv[2:]
subprocess.run(['cargo', *arguments, '--no-run', '--offline', '--locked'], check=True)
metadata = subprocess.run(['cargo', 'metadata', '--offline', '--locked', '--no-deps', '--format-version', '1'],
                          check=True, stdout=subprocess.PIPE).stdout
own = [argument for package in json.loads(metadata)['packages'] for argument in ('-p', package['name'])]
subprocess.run(['cargo', 'clean', '--offline', '--locked', *own], check=True)
with tarfile.open(out + '/cargo-target.tar', 'w') as archive:
    archive.add(os.environ['CARGO_TARGET_DIR'], '.')
"""


def compile_crates(output, image, project, arguments):
    """The same user, limits, paths and environment as a test of the product, plus a place for the result."""
    files = subprocess.run(['git', '-C', project, 'ls-files', '-z'], check=True, capture_output=True, text=True)
    runtime = '/tmp/devdesk-runtime'
    with tempfile.TemporaryDirectory(dir=output.parent) as scratch:
        scratch = Path(scratch).resolve()
        for name in ('work', 'runtime/tmp', 'out'):
            (scratch / name).mkdir(parents=True)
        # A copy, not a mount inside the other one: Docker Desktop releases those late.
        shutil.copytree(output / 'cargo', scratch / 'runtime/prepared/cargo')
        skeleton(Path(project), files.stdout.split('\0')[:-1], scratch / 'work')
        subprocess.run([
            'docker', 'run', '--rm', '--pull=never', '--network=none', '--read-only', '--cap-drop=ALL',
            '--security-opt=no-new-privileges', '--user', f'{os.getuid()}:{os.getgid()}',
            '--memory=4096m', '--cpus=4', '--pids-limit=512', '--tmpfs', '/tmp:rw,noexec,nosuid,size=512m',
            '--volume', f'{scratch}/work:/work:ro', '--volume', f'{scratch}/runtime:{runtime}',
            '--volume', f'{scratch}/out:/out', '--workdir', '/work',
            '--env', 'HOME=/tmp', '--env', f'TMPDIR={runtime}/tmp', '--env', f'CARGO_HOME={runtime}/cargo',
            '--env', f'CARGO_TARGET_DIR={runtime}/cargo-target', '--env', 'CARGO_INCREMENTAL=0',
            '--env', 'CARGO_PROFILE_DEV_DEBUG=0', '--entrypoint', 'python3', image, '-I', '-c', BUILD, '/out',
            *arguments], check=True)
        return (scratch / 'out/cargo-target.tar').read_bytes()


def wheels(output, image, requirements):
    """Only wheels, checked against the hashes of the requirements: nothing of a package runs here."""
    found = {}
    with tempfile.TemporaryDirectory(dir=output.parent) as scratch:
        for number, path in enumerate(requirements):
            target = Path(scratch).resolve() / str(number)
            target.mkdir()
            subprocess.run([
                'docker', 'run', '--rm', '--pull=never', '--read-only', '--cap-drop=ALL',
                '--security-opt=no-new-privileges', '--user', f'{os.getuid()}:{os.getgid()}',
                '--tmpfs', '/tmp:rw,nosuid,size=1g', '--env', 'HOME=/tmp',
                '--volume', f'{Path(path).resolve()}:/requirements.txt:ro', '--volume', f'{target}:/out',
                '--entrypoint', 'python3', image, '-I', '-m', 'pip', 'download', '--no-cache-dir', '--no-deps',
                '--disable-pip-version-check', '--require-hashes', '--only-binary=:all:',
                '--requirement', '/requirements.txt', '--dest', '/out'], check=True)
            found.update({f'pip/{wheel.name}': wheel.read_bytes() for wheel in target.iterdir()})
    return found


def publish(output, files, replaced):
    """Write the files and the manifest. Of the files listed before, those not `replaced` stay."""
    manifest = output / 'manifest.json'
    kept = [item for item in (json.loads(manifest.read_text()) if manifest.exists() else [])
            if not replaced(item['path'])]
    for path, data in files.items():
        (output / path).parent.mkdir(parents=True, exist_ok=True)
        (output / path).write_bytes(data)
    objects = kept + [{'path': path, 'sha256': digest(data)} for path, data in sorted(files.items())]
    text = json.dumps(objects, separators=(',', ':')).encode()
    manifest.write_bytes(text)
    return digest(text)


def main(arguments):
    if len(arguments) < 2 or (arguments[1] == '--compile' and len(arguments) < 5) \
            or (arguments[1] == '--wheels' and len(arguments) < 4):
        raise SystemExit(__doc__)
    output = Path(arguments[0]).resolve()
    output.mkdir(parents=True, exist_ok=True)
    if arguments[1] == '--compile':
        data = compile_crates(output, arguments[2], arguments[3], arguments[4:])
        print(f'compiled crates: {len(data) // 1024 ** 2} MB')
        print(publish(output, {TARGET: data}, lambda path: path == TARGET))
        return
    if arguments[1] == '--wheels':
        files = wheels(output, arguments[2], arguments[3:])
        shutil.rmtree(output / 'pip', ignore_errors=True)
        print(f'{len(files)} wheels in {output}')
        print(publish(output, files, lambda path: path.startswith('pip/')))
        return
    count, files = prepare(arguments[1:])
    shutil.rmtree(output / 'cargo', ignore_errors=True)
    (output / TARGET).unlink(missing_ok=True)
    print(f'{count} crates in {output}')
    print(publish(output, files, lambda path: path.startswith('cargo/') or path == TARGET))


if __name__ == '__main__':
    main(sys.argv[1:])
