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
    report, = directory.glob('pile-driving-report-*.zip')
    hidden = report.with_suffix('.hidden')
    report.rename(hidden)
    verify(directory, 'Release domain set mismatch')
    hidden.rename(report)
    unexpected = directory / 'retired-example.zip'
    shutil.copyfile(report, unexpected)
    verify(directory, 'retired-example.zip')
    unexpected.unlink()
    receipt = report.with_suffix('.zip.source.json')
    record = json.loads(receipt.read_text())
    record['commit'] = '0' * 40
    receipt.write_text(json.dumps(record))
    verify(directory, 'Stale package source or content: pile-driving-report')

    # A legitimate checkout of a different repository must fail before its build script is called.
    wrong = subprocess.run([sys.executable, ROOT / 'scripts/release/domains.py', 'build', '--name',
                            'pile-driving-report', directory / 'wrong.zip'],
                           env={**os.environ, 'DEVDESK_REPORT_SOURCE': str(ROOT)}, capture_output=True, text=True)
    assert wrong.returncode and 'Unexpected domain Git commit' in wrong.stderr, wrong.stderr
    print('refused unexpected report checkout')
