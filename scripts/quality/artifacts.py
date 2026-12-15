"""Build regular and coverage-only artifacts for the pilot report."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]


def sha(path):
    with path.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def build(out):
    artifacts = out / 'artifacts'
    maps = artifacts / 'coverage'
    maps.mkdir(parents=True, exist_ok=True)
    env = {**os.environ, 'DEVDESK_PYTHON': sys.executable}

    def run(*cmd, cwd=ROOT):
        subprocess.run(cmd, cwd=cwd, env=env, check=True)

    run('cargo', 'build', '--release', '--locked', '-p', 'devdesk-host')
    host = ROOT / 'target/release/devdesk-host'
    if sys.platform == 'darwin':
        run('./scripts/platform/macos/sign-macos.sh', str(host))
    run('npm', '--prefix', 'web', 'run', 'build:core')
    archives = []
    for domain in ('software-development', 'domain-onboarding'):
        archive = ROOT / 'target' / 'web' / f'{domain}.zip'
        run(sys.executable, f'plugins/{domain}/build.py', str(archive))
        archives.append(archive)

    archive = ROOT / 'target/web/intake-register.zip'
    run(sys.executable, 'tests/fixtures/intake/build.py', str(archive), '--ui')
    archives.append(archive)

    vite = ROOT / 'web/node_modules/.bin/vite'
    run(str(vite), 'build', '--config', 'vite.core.config.ts', '--sourcemap', 'hidden',
        '--outDir', str(maps / 'core'), cwd=ROOT / 'web')
    run(str(vite), 'build', '--sourcemap', 'hidden', '--outDir', str(maps / 'software'),
        cwd=ROOT / 'plugins/software-development/web')
    package = maps / 'software-development.zip'
    run(sys.executable, 'plugins/software-development/build.py', str(package), '--web-dir', str(maps / 'software'))

    (artifacts / 'host-capabilities.json').write_bytes(subprocess.check_output([host, 'capabilities', '--print']))
    files = [host, *archives, *sorted((ROOT / 'web/dist/core').rglob('*'))]
    identity = {'regular': {str(p.relative_to(ROOT)): sha(p) for p in files if p.is_file()},
                'coverage_only': {str(p.relative_to(artifacts)): sha(p) for p in sorted(maps.rglob('*')) if p.is_file()}}
    (artifacts / 'identity.json').write_text(json.dumps(identity, indent=2) + '\n')


if __name__ == '__main__':
    build(Path(sys.argv[1]).resolve())
