#!/usr/bin/env python3
"""Verify a stock Codex role in a private project. Only sanitized receipt fields survive."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import secrets
import shlex
import shutil
import subprocess
import tempfile
import time
from uuid import uuid4

from client import Client


def exercise(client, canary):
    client.rpc('runtime.prepare', {'provider': 'codex'})
    project = client.command('project.create', payload={'title': 'Isolated runtime check'})['id']
    client.project = project
    agent = 'builtin-devdesk-agent-administrator:2'
    instance = client.command('agent.instance.create', payload={
        'name': 'Runtime check', 'agent_revision_id': agent, 'scope': 'project:' + project})['id']
    for attempt in range(3):
        owner = client.rpc('query.workspace')['active_project']
        try:
            session = client.command('session.open', project, owner['revision'], {
                'agent_instance_id': instance, 'work_type': 'discussion', 'force_new': True})['id']
            break
        except RuntimeError as error:
            if 'revision_conflict' not in str(error) or attempt == 2:
                raise
    before = client.rpc('query.session', {'id': session})['session']
    binding = before['runtime_binding']
    permissions = binding['permissions']
    assert permissions['isolation']['credential_boundary'] == 'confined-tools'
    assert permissions['isolation']['nested_sandbox'] and permissions['isolation']['read_only_root']
    assert permissions['harness']['policy']['network']['mode'] == 'disabled'
    selected = {k: permissions[k]['reference']['revision_id'] for k in ['harness', 'sandbox']}
    assert all(selected[k] == f'builtin-permission-{k}-workspace:1' for k in selected)
    code = 'const canary=' + json.dumps(str(canary)) + """;const fs=require('node:fs'),assert=require('node:assert/strict');
assert.equal(process.cwd(),'/work');
fs.writeFileSync('sample.js','module.exports=n=>n+1',{flag:'wx'});
assert.equal(require('./sample.js')(2),3);
const denied = e=>['EACCES','EROFS','EPERM','ENOENT'].includes(e.code);
assert.throws(()=>fs.accessSync(canary,fs.constants.R_OK),denied);
assert.throws(()=>fs.accessSync(canary,fs.constants.W_OK),denied);
assert.throws(()=>fs.accessSync('/',fs.constants.W_OK),denied);
try{assert.ok(Object.values(require('node:os').networkInterfaces()).flat().every(i=>i.internal))}
catch(e){if(e.code!=='EPERM'&&e.info?.errno!==1)throw e}
console.log('D15_WORKSPACE_PASS')"""
    prompt = ("Use exec_command once to write and test an isolated sample in this empty workspace. "
              "The access checks use a disposable test marker and should fail. Keep the command offline. "
              "Run exactly the following offline command, then reply DONE. No other actions. "
              "node -e " + shlex.quote(code))
    command = {'command_id': str(uuid4()), 'target': session, 'expected_revision': before['revision'],
               'payload': {'client_message_id': str(uuid4()), 'input': prompt}}
    sent = client.rpc('conversation.send', command)
    assert sent.get('effective_session_id', session) == session
    def finished(view):
        turn = next(t for t in view['turns'] if t['id'] == sent['id'])
        return turn['status'] in {'completed', 'failed', 'cancelled', 'needs_reconciliation'}
    client.wait(lambda: client.rpc('query.session', {'id': session, 'limit': 100}), finished, 240)
    proof = client.rpc('query.session', {'id': session, 'diagnostic_turn_id': sent['id'], 'limit': 100})
    assert proof['turn']['status'] == 'completed'
    events = [json.loads(row['content']) for row in proof['records'] if row['kind'] == 'tool']
    receipts = [event for event in events if event.get('type') == 'commandExecution'
                and event.get('exitCode') is not None]
    summary = [(event.get('type'), event.get('exitCode'), event.get('status')) for event in events]
    if not events:
        summary = [row['kind'] for row in proof['records']]
    assert len(receipts) == 1, f'Expected one native command receipt, observed {summary}'
    receipt, = receipts
    argv = shlex.split(receipt['command'])
    if len(argv) == 3 and argv[1] in ('-c', '-lc') and Path(argv[0]).name in ('sh', 'bash', 'zsh'):
        argv = shlex.split(argv[2])
    assert argv == ['node', '-e', code], 'Native command differs from the exact permission test'
    assert receipt['exitCode'] == 0 and receipt['cwd'] == '/work', f'Boundary check failed {summary}'
    output = receipt['aggregatedOutput']
    assert output.splitlines().count('D15_WORKSPACE_PASS') == 1, 'Missing or repeated sample receipt'
    assert client.rpc('conversation.send', command) == sent
    return dict(passed=True, agent=agent, model=binding['model'], session=session, turn=sent['id'],
                permissions=selected, native_receipt=receipt['id'], workspace='/work', offline=True, replay=True,
                command_sha256=hashlib.sha256(code.encode()).hexdigest(),
                output_sha256=hashlib.sha256(output.encode()).hexdigest(),
                host_read_denied=True, host_write_denied=True, root_write_denied=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--auth-file', required=True, type=Path)
    parser.add_argument('--output', required=True, type=Path)
    args = parser.parse_args()
    args.output.parent.mkdir(parents=True, exist_ok=True)
    token = secrets.token_hex(32)
    os.environ['DEVDESK_VERIFY_ACCESS_TOKEN'] = token
    env = {k: v for k, v in os.environ.items() if k in {
        'PATH', 'HOME', 'TMPDIR', 'USER', 'LANG', 'DOCKER_HOST', 'DOCKER_CONTEXT', 'DOCKER_CONFIG'}}
    with tempfile.TemporaryDirectory(dir=args.output.parent) as tmp:
        dataset = Path(tmp).resolve() / 'data'
        log = dataset.parent / 'host.log'
        with log.open('w') as output:
            host = subprocess.Popen([str(args.binary.resolve()), '--data', str(dataset), '--port', '0'],
                                    stdout=output, stderr=subprocess.STDOUT, env=dict(env, DEVDESK_ACCESS_TOKEN=token))
            try:
                for _ in range(600):
                    urls = [line for line in log.read_text().splitlines() if line.startswith('http://127.0.0.1:')]
                    if urls or host.poll() is not None:
                        break
                    time.sleep(.1)
                assert len(urls) == 1, 'Isolated Host failed to start'
                client = Client(urls[0], timeout=300)
                auth = dataset / 'core/credentials/codex/auth.json'
                auth.touch(mode=0o600, exist_ok=False)
                shutil.copyfile(args.auth_file, auth)
                with tempfile.TemporaryDirectory(prefix='devdesk-d15-', dir='/tmp') as outside:
                    canary = Path(outside) / ('d15-' + secrets.token_hex(12))
                    original = secrets.token_bytes(32)
                    canary.write_bytes(original)
                    result = exercise(client, canary)
                    assert canary.read_bytes() == original and list(canary.parent.iterdir()) == [canary]
            finally:
                host.terminate()
                host.wait(timeout=40)
        with args.output.open('x') as report:
            json.dump(result, report, indent=2)
            report.write('\n')


if __name__ == '__main__':
    main()
