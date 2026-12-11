"""Exercise an actual Host binary built without the engineering feature."""

import base64
import json
from pathlib import Path
import sys
import tempfile
import time
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'tests/performance'))
from workbench_release import Client, sha256, start, stop


def check(host, report):
    with tempfile.TemporaryDirectory(prefix='devdesk-pure-host-') as temp:
        fixture = Path(temp)
        process, address = start(host, fixture / 'data', ROOT / 'web/dist/core', fixture)
        try:
            client = Client(address)
            with client.request('/capabilities') as response:
                capabilities = json.load(response)
            extensions = [f'{item["id"]}/{item["version"]}' for item in capabilities['extensions']]
            assert extensions == ['core.workspace/1'], extensions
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
            package = ROOT / 'tests/fixtures/domain-packages/software-development-current.zip'
            try:
                added = client.call('domain.install', archive=base64.b64encode(package.read_bytes()).decode())
                current = client.call('query.domain.active')
                client.call('domain.activate', digest=added['digest'], epoch=current['epoch'])
            except RuntimeError as failure:
                assert any(code in str(failure) for code in ('handler_unsupported', 'extension_unsupported', 'rpc_unsupported')), failure
                rejection = failure.args[0]
            else:
                raise AssertionError('The engineering package was activated without L1 engineering capabilities')
            report.write_text(json.dumps({'host_sha256': sha256(host), 'extensions': extensions,
                                          'workflow': started['id'], 'receipt': step['outputs']['receipt'],
                                          'status': step['status'], 'missing_capability_rejection': rejection},
                                         ensure_ascii=False, indent=2) + '\n')
        finally:
            stop(process)


if __name__ == '__main__':
    check(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve())
