"""Inject release-set errors in a disposable directory. Never alter the signed candidate."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def verify(directory, expected=None):
    proc = subprocess.run([sys.executable, ROOT / 'scripts/release/domains.py', 'verify', directory],
                          capture_output=True, text=True)
    if expected:
        assert proc.returncode and expected in proc.stderr, (expected, proc.stdout, proc.stderr)
        print('refused', expected)
    else:
        proc.check_returncode()


with tempfile.TemporaryDirectory(prefix='verify-domains-') as temp:
    directory = Path(temp)
    for path in Path(sys.argv[1]).glob('*.zip*'):
        shutil.copyfile(path, directory / path.name)
    verify(directory)

    # Sign only the disposable copies. Exercise the same exact-input check as CI
    # and make sure signing does not invalidate the pinned payload receipts.
    keys = json.loads(subprocess.check_output([
        'node', '--input-type=module', '-e',
        "import {generateKeyPair} from './sdk/domain/lib/sign.mjs'; console.log(JSON.stringify(generateKeyPair()));"
    ], cwd=ROOT))
    env = {**os.environ, 'DEVDESK_RELEASE_DOMAIN_KEY': keys['privateKeyPem'],
           'DEVDESK_RELEASE_DOMAIN_PUBLIC_KEY': keys['publicKeyBase64'],
           'DEVDESK_RELEASE_DOMAIN_KEY_ID': 'disposable-release-test'}
    sign = ROOT / 'scripts/release/sign-domains.sh'
    archives = sorted(directory.glob('*.zip'))
    duplicate = subprocess.run([sign, *archives[:-1], archives[0]], env=env, capture_output=True, text=True)
    assert duplicate.returncode and 'Missing signature input' in duplicate.stderr, duplicate.stderr
    print('refused duplicate signature input')
    subprocess.run([sign, *archives], env=env, stdout=subprocess.DEVNULL, check=True)
    verify(directory)
    print('verified signatures and original payload digests on disposable copies')

    package = archives[0]
    domain = json.loads(package.with_suffix('.zip.source.json').read_text())
    name = package.name.removesuffix(f'-{domain["version"]}.zip')
    hidden = package.with_suffix('.hidden')
    package.rename(hidden)
    verify(directory, 'Release domain set mismatch')
    hidden.rename(package)
    unexpected = directory / 'retired-example.zip'
    shutil.copyfile(package, unexpected)
    verify(directory, 'retired-example.zip')
    unexpected.unlink()
    receipt = package.with_suffix('.zip.source.json')
    record = json.loads(receipt.read_text())
    record['payload_sha256'] = '0' * 64
    receipt.write_text(json.dumps(record))
    verify(directory, f'Stale package source or content: {name}')

    # A legitimate checkout of a different repository must fail before its build script is called.
    wrong = subprocess.run([sys.executable, ROOT / 'scripts/release/domains.py', 'build', '--name',
                            'pile-driving-report', directory / 'wrong.zip'],
                           env={**os.environ, 'DEVDESK_REPORT_SOURCE': str(ROOT)}, capture_output=True, text=True)
    assert wrong.returncode and 'Invalid domain Git repository' in wrong.stderr, wrong.stderr
    print('refused unexpected report checkout')
