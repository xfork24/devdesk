"""Check a real Host, optionally with its own packaged SDK and software domain."""

import argparse
import base64
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
# Every Host offers the kernel's own extensions. The engineering ones need their crates.
KERNEL_EXTENSIONS = {'core.workspace/1', 'ocr.local/1', 'ocr.lighton/1'}
ENGINEERING_EXTENSIONS = {'engineering.git/1', 'engineering.tests/1'}
sys.path.insert(0, str(ROOT / 'tests/performance'))
from workbench_release import Client, sha256, start, stop


def check_catalog(host, client, basic, sdk, fixture):
    def compare(source, actual, expected):
        for field, value in expected.items():
            assert field in actual and actual[field] == value, f'{source}: {field}'

    def discover(*args):
        return json.loads(subprocess.check_output(
            ['node', sdk / 'cli/devdesk-domain.mjs', 'discover', *args], cwd=fixture,
            env={**os.environ, 'DEVDESK_PYTHON': sys.executable, 'DEVDESK_SDK': str(sdk)},
            timeout=60))

    full = json.loads(subprocess.check_output([host, 'capabilities', '--describe']))
    lite = json.loads(subprocess.check_output([host, 'capabilities', '--print']))
    assert full.keys() == lite.keys() | {'discovery'}
    compare('--describe', full, lite)
    catalog = json.loads((sdk / 'catalog.json').read_text())
    compare('catalog.json', catalog, full)
    assert catalog.keys() == full.keys()
    assert 'discovery' not in basic
    with client.request('/capabilities?detail=1') as response:
        detail = json.load(response)
    for snapshot, cli in ((basic, lite), (detail, full)):
        compare('HTTP', {**snapshot, 'host_version': snapshot['version']}, cli)
        assert snapshot['execution_mode'] == 'live'
    compare('SDK offline', discover(), full)
    compare('SDK online', discover('--url', client.origin), full)
    path = fixture / 'lite.json'
    path.write_text(json.dumps(lite))
    compare('SDK lite', discover('--catalog', path), {**lite, 'discovery': None})


def check(host, report, *, sdk=None, software=None, engineering=False):
    with tempfile.TemporaryDirectory(prefix='devdesk-pure-host-') as temp:
        fixture = Path(temp)
        # This contract runs before any Web build on the Rust matrix.
        process, address = start(host, fixture / 'data', None, fixture)
        try:
            client = Client(address)
            with client.request('/capabilities') as response:
                capabilities = json.load(response)
            extensions = [f'{item["id"]}/{item["version"]}' for item in capabilities['extensions']]
            expected = KERNEL_EXTENSIONS | (ENGINEERING_EXTENSIONS if engineering else set())
            assert sorted(extensions) == sorted(expected), extensions
            if sdk:
                check_catalog(host, client, capabilities, sdk, fixture)
            project = client.call('project.create', command_id=str(uuid4()), payload={'title': 'Pure L0 check'})
            started = client.call('workflow.start', command_id=str(uuid4()), project_id=project['id'],
                                  target=project['id'], expected_revision=1, payload={
                                      'workflow_ref': 'builtin-devdesk-workflow-smoke:1',
                                      'standard_ref': 'builtin-devdesk-standard-maintenance:1',
                                      'orchestration': {'mode': 'rust'}})
            params = {'id': started['id'], 'project_id': project['id'], 'view': 'status'}
            until = time.monotonic() + 30
            while time.monotonic() < until:
                instance = client.call('query.workflow_instance', **params)
                step = instance['runtime']['steps'][0]
                if step.get('status') == 'waiting_confirmation':
                    break
                time.sleep(.1)
            else:
                raise TimeoutError('The self-check never produced an operator-ready receipt')
            assert step['outputs']['receipt'], step
            package = software or ROOT / 'tests/fixtures/domain-packages/software-development-current.zip'
            rejection = None
            try:
                added = client.call('domain.install', archive=base64.b64encode(package.read_bytes()).decode())
                current = client.call('query.domain.active')
                client.call('domain.activate', digest=added['digest'], epoch=current['epoch'])
            except RuntimeError as failure:
                assert not engineering and any(code in str(failure) for code in ('handler_unsupported', 'extension_unsupported', 'rpc_unsupported')), failure
                rejection = failure.args[0]
            else:
                assert engineering, 'The engineering package was activated without L1 engineering capabilities'
            report.write_text(json.dumps({'host_sha256': sha256(host), 'extensions': extensions,
                                          'workflow': started['id'], 'receipt': step['outputs']['receipt'],
                                          'status': step['status'], 'missing_capability_rejection': rejection},
                                         ensure_ascii=False, indent=2) + '\n')
        finally:
            stop(process)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('host', 'report', '--sdk', '--software'):
        parser.add_argument(name, type=lambda path: Path(path).resolve())
    parser.add_argument('--engineering', action='store_true')
    args = parser.parse_args()
    check(**vars(args))
    print(f'Host check passed for {args.host}, evidence in {args.report}')
