#!/usr/bin/env python3
"""AH-16: the shipped units on a Linux that systemd started, from the release archive to requests.

  sudo python3 tests/entrypoints/runtime_deployment.py --archive HOST.tar.gz --packages DIR --out DIR [step ...]

Needs a machine that may be thrown away: it installs accounts, units and a database. DIR holds
esm.zip and wasm.zip of tests/fixtures/deployment/build.py. `minio` has to be on PATH, and Docker
or a Podman of root runs PostgreSQL; both are part of the test, not of the deployment.

Without steps it runs all of them. For a real reboot run `install` to `prepare`, reboot, `recovered`.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import pwd
import secrets
import shutil
import subprocess
import sys
import tarfile
import time
import urllib.error
import urllib.request
import uuid

DEPLOY = Path('/opt/devdesk/scripts/domain/deploy')
STATE = Path('/root/devdesk-deployment.json')
SOCKET = 'unix:///run/devdesk-containers/engine.sock'
ENGINE = 'devdesk-containers'
HANDLERS = Path('/var/lib/devdesk-handlers')
ROLES = ('control', 'runtime', 'adapter')
UNITS = [f'devdesk@{role}' for role in ROLES]
URL = 'http://127.0.0.1:9071'


def sh(*command, account=None, check=True, quiet=False):
    if account:
        # Match the service environment even when runuser inherits the
        # runner's XDG configuration or container storage settings via PAM.
        command = ('runuser', '-u', account, '--', '/usr/bin/env', '-i',
                   'PATH=/usr/bin:/bin', f'HOME={pwd.getpwnam(account).pw_dir}',
                   f'USER={account}', f'LOGNAME={account}', 'LANG=C.UTF-8', *command)
    done = subprocess.run([str(c) for c in command], text=True, capture_output=True, cwd='/')
    if check and done.returncode:
        raise AssertionError((command, done.returncode, done.stdout[-2000:], done.stderr[-2000:]))
    return done if quiet else done.stdout.strip()


def until(found, seconds, what):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        value = found()
        if value:
            return value
        time.sleep(0.3)
    raise AssertionError(f'not within {seconds}s: {what}')


def user(*args):
    return sh('systemctl', '--user', f'--machine={ENGINE}@.host', *args)


def engine(*args, **options):
    return sh('podman', '--url', SOCKET, *args, **options)


def private(path, value, account='root'):
    entry = pwd.getpwnam(account)
    path.unlink(missing_ok=True)
    with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'w') as file:
        file.write(value if isinstance(value, str) else json.dumps(value))
        file.flush()
        os.fsync(file.fileno())
    os.chown(path, entry.pw_uid, entry.pw_gid)


class State(dict):
    def save(self):
        private(STATE, dict(self))


def show(unit, key):
    return sh('systemctl', 'show', '--value', f'--property={key}', unit)


def node_check(*args):
    done = sh(sys.executable, DEPLOY / 'check-node.py', *args, check=False, quiet=True)
    return done.returncode, done.stdout + done.stderr


def supplies(state):
    """PostgreSQL and MinIO. Both return by themselves after a reboot. A published port of a
    container would be forwarded to an address that the units may not reach."""
    runner = shutil.which('docker') or shutil.which('podman')
    state.update(owner=secrets.token_hex(16), application=secrets.token_hex(16), runner=runner)
    private(Path('/root/harness-pg.env'), f'POSTGRES_PASSWORD={state["owner"]}\n')
    private(Path('/root/harness-s3.env'), f'MINIO_ROOT_USER=store\nMINIO_ROOT_PASSWORD={state["owner"]}\nMINIO_BROWSER=off\n')
    Path('/var/lib/harness-s3/runtime').mkdir(parents=True, exist_ok=True)
    shutil.copy(shutil.which('minio'), '/usr/local/bin/harness-minio')
    sh(runner, 'pull', '--quiet', 'docker.io/library/postgres:17-alpine')
    for name, lines in {
        'harness-pg': f'''ExecStartPre=-{runner} rm -f harness-pg
ExecStart={runner} run --rm --name harness-pg --env-file /root/harness-pg.env --network host -v harness-pg:/var/lib/postgresql/data docker.io/library/postgres:17-alpine -c listen_addresses=127.0.0.1''',
        'harness-s3': '''EnvironmentFile=/root/harness-s3.env
ExecStart=/usr/local/bin/harness-minio server /var/lib/harness-s3 --address 127.0.0.1:9000''',
    }.items():
        Path(f'/etc/systemd/system/{name}.service').write_text(
            f'[Unit]\nAfter=network-online.target docker.service\nWants=network-online.target\n[Service]\n{lines}\nRestart=always\nRestartSec=2\n[Install]\nWantedBy=multi-user.target\n')
    sh('systemctl', 'daemon-reload')
    sh('systemctl', 'enable', '--now', 'harness-pg', 'harness-s3')
    until(lambda: sql(state, 'SELECT 1', check=False).returncode == 0, 90, 'PostgreSQL')
    # The server of the image's own initialization answers first and then ends.
    time.sleep(3)
    until(lambda: sql(state, 'SELECT 1', check=False).returncode == 0, 60, 'PostgreSQL')
    sql(state, f"CREATE ROLE devdesk_app LOGIN PASSWORD '{state['application']}'")


def sql(state, text, check=True):
    return sh(state['runner'], 'exec', 'harness-pg', 'psql', '-h', '127.0.0.1', '-U', 'postgres',
              '-Atqc', text, check=check, quiet=True)


def release_member(member, destination):
    # The data filter drops directory modes. An inherited default ACL can
    # still grant group write even with umask 022. Restore only canonical
    # release modes, after applying tarfile's path and ownership checks.
    safe = tarfile.data_filter(member, destination)
    if safe.isdir() and member.mode == 0o755:
        return safe.replace(mode=0o755)
    if safe.isfile() and member.mode in (0o644, 0o755):
        return safe
    raise ValueError(f'Unexpected release member or mode: {member.name}')


def install(args, state):
    """The guide: unpack, install.sh, configure, pull, check."""
    with tarfile.open(args.archive) as archive:
        root = archive.getnames()[0].split('/')[0]
        archive.extractall('/opt', filter=release_member)
    sh(Path('/opt') / root / 'scripts/domain/deploy/install.sh')
    code, text = node_check('--role', 'runtime')
    (args.out / 'check-before.txt').write_text(text)
    assert code == 1 and '/etc/devdesk/runtime.json' in text and '处理器镜像' in text, text
    supplies(state)
    engine('pull', '--quiet', (DEPLOY / 'worker-image').read_text().strip())
    configure(args, state)
    sh('systemctl', 'start', 'devdesk-migrate')
    first = json.loads(Path('/etc/devdesk/control.json').read_text())
    owner = f'postgresql://postgres:{state["owner"]}@127.0.0.1:5432/postgres'
    member = Path('/var/lib/devdesk-control/wasm.json')
    second = json.loads(member.read_text())
    # Only the first start of a scope needs the owner of the database.
    private(Path('/etc/devdesk/control.json'), {**first, 'database': owner, 'bootstrap': True})
    private(member, {**second, 'database': owner, 'bootstrap': True}, 'devdesk-control')
    sh('systemctl', 'start', 'devdesk@control')
    sh('systemctl', 'stop', 'devdesk@control')
    private(Path('/etc/devdesk/control.json'), first)
    private(member, second, 'devdesk-control')
    code, text = node_check()
    (args.out / 'check-after.txt').write_text(text)
    assert code == 0, text
    sh('systemctl', 'enable', '--now', *UNITS)


def configure(args, state):
    packages = Path('/opt/devdesk-packages')
    packages.mkdir(exist_ok=True)
    state['tokens'] = {role: secrets.token_hex(24) for role in ('requester', 'admin', 'reviewer')}
    tokens = {token: {'principal': role, 'role': role} for role, token in state['tokens'].items()}
    made = {}
    for name in ('esm', 'wasm'):
        file = packages / f'{name}.zip'
        shutil.copyfile(args.packages / f'{name}.zip', file)
        digest = hashlib.sha256(file.read_bytes()).hexdigest()
        made[name] = dict(
            namespace='prod', tenant=f'demo-{name}', project_id='test', service='intake-register.register',
            version=1, generation=uuid.uuid4().hex, bucket='http://127.0.0.1:9000/runtime', access='store',
            secret=state['owner'], digest=digest, packages={digest: str(file)}, lease_ms=10000,
            database=f'postgresql://devdesk_app:{state["application"]}@127.0.0.1:5432/postgres')
    # The members of a process are private files of its account.
    control = {'tokens': tokens, 'stop_drain_ms': 500}
    for role, more in {'control': control, 'runtime': {}}.items():
        home = Path(f'/var/lib/devdesk-{role}')
        private(home / 'wasm.json', {**made['wasm'], **more}, f'devdesk-{role}')
    private(Path('/etc/devdesk/control.json'),
            {**made['esm'], **control, 'catalog': {'wasm': '/var/lib/devdesk-control/wasm.json'}})
    private(Path('/etc/devdesk/runtime.json'),
            {**made['esm'], 'runtime_pool': ['/var/lib/devdesk-runtime/wasm.json'], 'parallel_requests': 2,
             'containers': {'socket': SOCKET.removeprefix('unix://'), 'directory': str(HANDLERS)}})
    private(Path('/etc/devdesk/adapter.json'),
            {**made['esm'], 'adapter_keys': {'bank': secrets.token_hex(24)},
             'adapter_identity': {'principal': 'adapter', 'role': 'adapter'}})
    private(Path('/etc/devdesk/migrate.json'),
            {'database': f'postgresql://postgres:{state["owner"]}@127.0.0.1:5432/postgres'})
    Path('/etc/devdesk/migrate.env').write_text('DEVDESK_MIGRATE_ARGS="--application devdesk_app"\n')
    state.save()


def rpc(state, method, role='requester', service='', **params):
    scope = {'project_id': 'test', 'service': 'intake-register.register', 'version': 1}
    call = urllib.request.Request(
        URL + ('/services/wasm' if service == 'wasm' else '') + '/rpc',
        data=json.dumps({'jsonrpc': '2.0', 'id': 1, 'method': 'service.' + method, 'params': {**scope, **params}}).encode(),
        headers={'Content-Type': 'application/json', 'Authorization': 'Bearer ' + state['tokens'][role]})
    try:
        with urllib.request.urlopen(call, timeout=30) as reply:
            return json.load(reply)['result']
    except urllib.error.HTTPError as error:
        raise AssertionError((method, error.code, error.read()[:500])) from error


def submit(state, title, service='', mode='none'):
    return rpc(state, 'submit', service=service, input={'title': title}, interaction_mode=mode,
               request_key=uuid.uuid4().hex)['request_id']


def finished(state, rid, service='', seconds=90):
    def poll():
        row = rpc(state, 'get', service=service, request_id=rid)
        assert row['status'] not in ('failed', 'blocked'), row
        return row['status'] == 'completed' and row
    return until(poll, seconds, f'request {rid} {service}')


def serve(state):
    """One request of each package, each to its end."""
    asked = [(submit(state, 'file-parity'), ''), (submit(state, 'wasm', 'wasm'), 'wasm')]
    for rid, service in asked:
        assert finished(state, rid, service)['result']['confirmed'] is False


def healthy():
    try:
        return urllib.request.urlopen(URL + '/health', timeout=3).status == 200
    except OSError:
        return False


def requests(args, state):
    until(healthy, 30, 'Control')
    serve(state)
    rows = rpc(state, 'health', 'admin')
    # supplies() runs a single PostgreSQL instance with no standby. The
    # missing durability guarantee must be visible even when both jobs work.
    assert rows['alerts'] == ['durability_off'], rows['alerts']
    assert [r['usable'] for r in rows['runtimes']] == [True], rows['runtimes']


def isolation(args, state):
    """What the accounts, the units and a running handler can and cannot reach."""
    for role in ROLES:
        name = f'devdesk-{role}'
        assert show(f'devdesk@{role}', 'ActiveState') == 'active'
        groups = sh('id', '-nG', name).split()
        assert groups == [name], groups
        for other in ROLES:
            assert sh('test', '-r', f'/etc/devdesk/{other}.json', account=name, check=False, quiet=True).returncode
        reaches = sh('podman', '--url', SOCKET, 'info', account=name, check=False, quiet=True).returncode == 0
        assert reaches == (role == 'runtime'), role
        assert role == 'runtime' or sh('ls', HANDLERS, account=name, check=False, quiet=True).returncode
        # Sockets of root are not in the /run of the service, even when Docker started later.
        seen = sh('nsenter', '-t', show(f'devdesk@{role}', 'MainPID'), '-m', 'ls', '/run').split()
        allowed = {'credentials', 'systemd', 'devdesk-containers'} if role == 'runtime' else {'credentials', 'systemd'}
        assert set(seen) <= allowed, seen
    assert sh('test', '-e', '/root/x', account=ENGINE, check=False, quiet=True).returncode
    (worker, *_) = engine('ps', '--quiet', '--no-trunc').split()
    facts = json.loads(engine('inspect', worker))[0]
    status = dict(line.split(':', 1) for line in Path(f'/proc/{facts["State"]["Pid"]}/status').read_text().splitlines())
    uid = int(status['Uid'].split()[0])
    first = next(int(line.split(':')[1]) for line in Path('/etc/subuid').read_text().splitlines() if line.startswith(ENGINE))
    assert first <= uid < first + 65536, uid
    assert int(status['CapBnd'], 16) == 0 and status['NoNewPrivs'].strip() == '1' and status['Seccomp'].strip() == '2'
    group = Path('/sys/fs/cgroup' + Path(f'/proc/{facts["State"]["Pid"]}/cgroup').read_text().strip().split('::')[1])
    limits = {name: next((p / name).read_text().strip() for p in (group, *group.parents)
                         if (p / name).exists() and (p / name).read_text().strip().split()[0] != 'max')
              for name in ('memory.max', 'cpu.max', 'pids.max')}
    assert limits == {'memory.max': '134217728', 'cpu.max': '100000 100000', 'pids.max': '48'}, limits
    assert facts['HostConfig']['LogConfig']['Type'] == 'none' and facts['HostConfig']['NetworkMode'] == 'none'
    for mount in facts['Mounts']:
        assert Path(mount['Source']).parent.parent == HANDLERS and not mount['RW'], mount
    (args.out / 'isolation.json').write_text(json.dumps({'uid': uid, 'limits': limits, 'status': {
        k: v.strip() for k, v in status.items() if k.startswith(('Cap', 'Uid', 'NoNew', 'Seccomp'))}}, indent=1))
    (args.out / 'security.txt').write_text('\n'.join(
        sh('systemd-analyze', 'security', unit, '--no-pager', check=False) for unit in UNITS))


def listen(args, state):
    """Control names an address it cannot use, and serves on one it can."""
    file = Path('/etc/devdesk/control.json')
    cfg = json.loads(file.read_text())
    sh('systemctl', 'stop', 'devdesk@control')
    try:
        for address, reason in {'control.example': '"code":"invalid_listen"', '203.0.113.9': '"code":"bind_failed"'}.items():
            private(file, {**cfg, 'listen': address})
            assert sh('systemctl', 'start', 'devdesk@control', check=False, quiet=True).returncode
            sh('systemctl', 'stop', 'devdesk@control')
            told = sh('journalctl', '-u', 'devdesk@control', '-n', '30', '-o', 'cat', '--no-pager')
            assert '"process.failed"' in told and reason in told, told
        private(file, {**cfg, 'listen': '0.0.0.0'})
        sh('systemctl', 'start', 'devdesk@control')
        open_to = sh('ss', '-Hltn', 'sport = :9071')
        assert '0.0.0.0:9071' in open_to and healthy(), open_to
        invocation = show('devdesk@control', 'InvocationID')
        assert invocation
        told = sh('journalctl', f'_SYSTEMD_INVOCATION_ID={invocation}', '-o', 'cat', '--no-pager')
        assert '"listener.unprotected"' in told, told
    finally:
        private(file, cfg)
        sh('systemctl', 'restart', 'devdesk@control')
    assert '127.0.0.1:9071' in sh('ss', '-Hltn', 'sport = :9071')


def left_over():
    return [p.name for p in HANDLERS.glob('run-*')], engine('ps', '--all', '--quiet').split()


def restart(args, state):
    """An orderly stop finishes or returns the work, in time, and leaves nothing behind."""
    rid = submit(state, 'file-parity')
    began = time.monotonic()
    sh('systemctl', 'stop', *UNITS)
    seconds = time.monotonic() - began
    assert seconds < 60, seconds
    for unit in UNITS:
        assert show(unit, 'Result') == 'success', (unit, show(unit, 'Result'))
    assert left_over() == ([], []), left_over()
    sh('systemctl', 'start', *UNITS)
    until(healthy, 30, 'Control')
    finished(state, rid)
    serve(state)
    print(f'  stopped in {seconds:.1f}s')


def crash(args, state):
    """A killed Runtime comes back, and what it left is cleared by the next one."""
    serve(state)
    old_files, old_workers = left_over()
    assert len(old_files) == 1 and old_workers, (old_files, old_workers)
    rid = submit(state, 'file-parity')
    pid = show('devdesk@runtime', 'MainPID')
    sh('kill', '-9', pid)
    until(lambda: show('devdesk@runtime', 'ActiveState') == 'active' and show('devdesk@runtime', 'MainPID') not in ('0', pid),
          60, 'restart after a crash')
    finished(state, rid)
    files, workers = left_over()
    assert len(files) == 1 and files != old_files, files
    assert not set(workers) & set(old_workers), (workers, old_workers)


def fault(state, code):
    def poll():
        rows = rpc(state, 'health', 'admin')
        return 'node_unusable' in rows['alerts'] and next((r for r in rows['runtimes'] if r['code'] == code), None)
    return until(poll, 90, code)


def recovers(state, rid):
    until(lambda: 'node_unusable' not in rpc(state, 'health', 'admin')['alerts'], 90, 'healthy node')
    finished(state, rid)


def broken(args, state):
    """Without its engine the node says so and claims nothing. WebAssembly goes on."""
    user('stop', f'{ENGINE}.socket', f'{ENGINE}.service')
    seen = fault(state, 'docker_daemon_unavailable')
    rid = submit(state, 'broken')
    finished(state, submit(state, 'meanwhile', 'wasm'), 'wasm')
    time.sleep(5)
    assert rpc(state, 'get', request_id=rid)['status'] == 'queued'
    assert show('devdesk@runtime', 'ActiveState') == 'active'
    user('start', f'{ENGINE}.socket')
    recovers(state, rid)
    print('  ' + seen['message'])


def unlimited(args, state):
    """An engine that ignores the limits without a word is refused, and named."""
    # The same Podman as a system unit: it has no systemd that would make a scope with limits.
    uid, path = pwd.getpwnam(ENGINE).pw_uid, SOCKET.removeprefix('unix://')
    unit = Path('/etc/systemd/system/harness-engine.service')
    unit.write_text(f'''[Service]
User={ENGINE}
Delegate=yes
Environment=HOME=/var/lib/{ENGINE} XDG_RUNTIME_DIR=/run/user/{uid}
ExecStart=/usr/bin/podman --cgroup-manager=cgroupfs system service --time=0 {SOCKET}
ExecStartPost=/bin/sh -c 'until test -S {path}; do sleep 0.1; done; chmod 660 {path}'
''')
    user('stop', f'{ENGINE}.socket', f'{ENGINE}.service')
    assert not Path(path).exists()
    try:
        sh('systemctl', 'daemon-reload')
        sh('systemctl', 'start', 'harness-engine')
        sh('systemctl', 'restart', 'devdesk@runtime')
        seen = fault(state, 'sandbox_unconfined')
        rid = submit(state, 'unlimited')
        time.sleep(5)
        assert rpc(state, 'get', request_id=rid)['status'] == 'queued'
    finally:
        sh('systemctl', 'stop', 'harness-engine')
        unit.unlink()
        sh('systemctl', 'daemon-reload')
        user('start', f'{ENGINE}.socket')
    recovers(state, rid)
    print('  ' + seen['message'])


def image(args, state):
    """All roles from the container image. Its Runtime answers for WebAssembly and refuses ESM."""
    runner, tag = state['runner'], 'devdesk-host:test'
    sh(runner, 'build', '-f', DEPLOY / 'image/Dockerfile', '-t', tag, os.path.realpath('/opt/devdesk'))
    size = int(sh(runner, 'image', 'inspect', '--format', '{{.Size}}', tag)) // 1_000_000
    root = Path('/var/lib/harness-image')
    root.mkdir(mode=0o711, exist_ok=True)
    names = [f'harness-{role}' for role in ROLES]
    sh('systemctl', 'stop', *UNITS)
    try:
        for role in ROLES:
            home = root / role
            home.mkdir(mode=0o700, exist_ok=True)
            os.chown(home, 65532, 65532)
            files = {'cluster.json': json.loads(Path(f'/etc/devdesk/{role}.json').read_text())}
            files['cluster.json'].pop('containers', None)
            if role != 'adapter':
                inside = '/run/devdesk/wasm.json'
                key, value = ('catalog', {'wasm': inside}) if role == 'control' else ('runtime_pool', [inside])
                files['cluster.json'][key] = value
                files['wasm.json'] = json.loads(Path(f'/var/lib/devdesk-{role}/wasm.json').read_text())
            for name, value in files.items():
                private(home / name, value)
                os.chown(home / name, 65532, 65532)
            sh(runner, 'run', '-d', '--name', f'harness-{role}', '--network', 'host', '--read-only', '--cap-drop=ALL',
               '--security-opt=no-new-privileges', '--tmpfs', '/tmp:mode=1777', '--memory=1g', '--pids-limit=1024',
               '-v', f'{home}:/run/devdesk:ro', '-v', '/opt/devdesk-packages:/opt/devdesk-packages:ro',
               tag, '--role', role, '--port', '9071')
        until(healthy, 60, 'Control from the image')
        esm = submit(state, 'image')
        finished(state, submit(state, 'image', 'wasm'), 'wasm')
        seen = fault(state, 'docker_daemon_unavailable')
        assert rpc(state, 'get', request_id=esm)['status'] == 'queued'
        running = json.loads(sh(runner, 'inspect', *names))
        assert all(box['State']['Running'] for box in running), running
        assert {box['Config']['User'] for box in running} == {'65532:65532'}
    finally:
        logs = [sh(runner, 'logs', name, check=False, quiet=True) for name in names]
        (args.out / 'image.log').write_text('\n'.join(f'{n}\n{l.stdout}{l.stderr}' for n, l in zip(names, logs)))
        sh(runner, 'rm', '-f', *names, check=False)
        sh('systemctl', 'start', *UNITS)
    recovers(state, esm)
    print(f'  {size} MB; ESM without an engine: {seen["message"]}')


def prepare(args, state):
    """Work that a reboot interrupts: one request waits for a person, one runs."""
    waiting = submit(state, 'reboot', mode='interactive')
    question = until(lambda: rpc(state, 'get', request_id=waiting).get('interaction'), 60, 'a question')
    state['reboot'] = {'waiting': waiting, 'question': question, 'boot': Path('/proc/sys/kernel/random/boot_id').read_text(),
                       'running': submit(state, 'file-parity')}
    state.save()


def recovered(args, state):
    """Nobody started anything by hand after the reboot."""
    before = state['reboot']
    booted = Path('/proc/sys/kernel/random/boot_id').read_text() != before['boot']
    if not booted:
        # A runner cannot reboot. Everything ends, the engine's user manager too, and starts again.
        uid = pwd.getpwnam(ENGINE).pw_uid
        sh('systemctl', 'stop', *UNITS, f'user@{uid}.service')
        sh('systemctl', 'start', f'user@{uid}.service', *UNITS)
    until(healthy, 120, 'Control')
    until(lambda: all(show(unit, 'ActiveState') == 'active' for unit in UNITS), 120, 'all roles')
    finished(state, before['running'], seconds=180)
    q = before['question']
    rpc(state, 'respond', 'reviewer', request_id=before['waiting'], command_id=uuid.uuid4().hex,
        interaction_id=q['interaction_id'], revision=q['revision'], answer={}, action='confirm')
    assert finished(state, before['waiting'])['result']['confirmed'] is True
    serve(state)
    assert len(left_over()[0]) == 1, left_over()
    print('  after a reboot' if booted else '  after stopping and starting everything (no reboot)')


STEPS = {f.__name__: f for f in
         (install, requests, isolation, listen, restart, crash, broken, unlimited, image, prepare, recovered)}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('steps', nargs='*', choices=[[], *STEPS], default=[])
    parser.add_argument('--archive', type=Path)
    parser.add_argument('--packages', type=Path)
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    args.out = args.out.resolve()
    args.out.mkdir(parents=True, exist_ok=True)
    state = State(json.loads(STATE.read_text()) if STATE.exists() else {})
    try:
        for name in args.steps or STEPS:
            began = time.monotonic()
            print(f'{name}: {STEPS[name].__doc__.splitlines()[0] if STEPS[name].__doc__ else "both packages answer"}', flush=True)
            STEPS[name](args, state)
            print(f'{name}: OK {time.monotonic() - began:.0f}s', flush=True)
    finally:
        with (args.out / 'journal.log').open('w') as log:
            units = [part for unit in UNITS + ['devdesk-migrate'] for part in ('-u', unit)]
            subprocess.run(['journalctl', '--no-pager', '-b', *units], stdout=log)
        with (args.out / 'engine.log').open('w') as log:
            uid = sh('id', '-u', ENGINE, check=False, quiet=True).stdout.strip()
            subprocess.run(['journalctl', '--no-pager', '-b', f'_UID={uid or 0}'], stdout=log)


if __name__ == '__main__':
    main()
