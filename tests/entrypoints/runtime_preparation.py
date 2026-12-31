#!/usr/bin/env python3
"""Real HTTP/SQLite boundary with an explicit fake Docker CLI; no models/network/images."""
import base64
import concurrent.futures
import http.cookiejar
import json
import os
from pathlib import Path
import subprocess
import shutil
import signal
import sys
import tempfile
import time
import urllib.request
from zipfile import ZipFile

from pathlib import Path as _Path
import sys as _sys
_sys.path.insert(0, str(_Path(__file__).resolve().parents[1] / "support"))
from host_session import session_body

ROOT = Path(__file__).resolve().parents[2]
BINARY = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else ROOT / 'target/debug/devdesk-host'
DEVELOPMENT_DOTENV = '--development-dotenv' in sys.argv[2:]

def lists_own_leftovers(call):
    """A periodic cleanup listing: it reads, and only what carries a label of this Host."""
    listing = call[:1] == ['ps'] or call[:2] in (['network', 'ls'], ['volume', 'ls'])
    return listing and any(part.startswith('--filter=label=devdesk.') for part in call)

def finds_the_daemon(call):
    """Without DOCKER_HOST a Host asks the CLI which daemon it talks to."""
    return call == ['context', 'inspect', '--format', '{{.Endpoints.docker.Host}}']

def assert_no_harness_docker_calls(root, *datasets):
    log = root / 'calls'
    calls = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
    dataset_labels = tuple(f'label=devdesk.root={(root / dataset).resolve()}/' for dataset in datasets)
    for call in calls:
        worker_cleanup = len(call) == 3 and call[:2] == ['rm', '-f'] and call[2].startswith('devdesk-domain-')
        project_cleanup_scan = (
            len(call) == 5 and call[:3] == ['ps', '--all', '--filter']
            and call[3].startswith(dataset_labels)
            and call[4] == '--quiet'
        )
        assert worker_cleanup or project_cleanup_scan or lists_own_leftovers(call) or finds_the_daemon(call), call

with tempfile.TemporaryDirectory(prefix='devdesk-prepare-') as tmp:
    root = Path(tmp)
    # The GitHub API is a declared fixture; clone/worktree operations use real Git
    # against a private local repository, never the user's repositories or network.
    real_git = shutil.which('git')
    source = root / 'source'
    subprocess.run([real_git, 'init', '-q', '-b', 'main', str(source)], check=True)
    (source/'README.md').write_text('isolated Git fixture\n')
    subprocess.run([real_git, '-C', str(source), 'add', 'README.md'], check=True)
    subprocess.run([real_git, '-C', str(source), '-c', 'user.name=Fixture', '-c', 'user.email=fixture@localhost', '-c', 'commit.gpgSign=false', 'commit', '-qm', 'fixture'], check=True)
    head = subprocess.check_output([real_git, '-C', str(source), 'rev-parse', 'HEAD'], text=True).strip()
    gh = root / 'gh'
    gh.write_text('#!' + sys.executable + '\n' + r'''
import json,os,sys
from pathlib import Path
args = sys.argv[1:]
root = Path(os.environ['DEVDESK_DOCKER_FIXTURE'])
assert args[:3] == ['api', '--hostname', 'github.com']
if (root/'require-github-token').exists():
    token = os.environ.get('GH_TOKEN')
    if not token:
        print('To get started with GitHub CLI, please run: gh auth login', file=sys.stderr)
        sys.exit(4)
    if token != 'fixture-valid-token':
        print(json.dumps({'status': '401'}))
        sys.exit(1)
if args[3] == 'user':
    assert args[4:] == ['--jq', '.login']
    print('fixture-account')
else:
    assert args[3] == 'graphql'
    print(json.dumps({'data':{'repository':{'id':'fixture-repository','nameWithOwner':'fixture/repository','viewerPermission':'WRITE','ref':{'target':{'oid':os.environ['DEVDESK_GIT_HEAD']}},'branchProtectionRules':{'totalCount':0,'pageInfo':{'hasNextPage':False}},'rulesets':{'nodes':[],'pageInfo':{'hasNextPage':False}}}}}))
''')
    gh.chmod(0o755)
    curl = root / 'curl'
    curl.write_text('#!' + sys.executable + '\n' + r'''
import json,os,sys
from pathlib import Path
args = sys.argv[1:]
assert args[0] == '--disable' and args[args.index('--max-redirs') + 1] == '0'
assert all('fixture-ollama-key' not in arg and 'fixture-deepseek-key' not in arg for arg in args)
header = sys.stdin.read()
if header:
    assert args[args.index('--header') + 1] == '@-'
    if args[-1] == 'https://api.deepseek.com/models':
        assert header == 'Authorization: Bearer fixture-deepseek-key\n'
        status_path = Path(os.environ['DEVDESK_DOCKER_FIXTURE']) / 'deepseek-auth-refused'
        if status_path.exists():
            sys.stdout.write('{}\n401')
        else:
            sys.stdout.write(json.dumps({'data': [{'id': 'deepseek-flash', 'name': 'Flash', 'context_window': 1048576, 'max_output_tokens': 393216}, {'id': 'deepseek-v4-pro'}]}) + '\n200')
        sys.exit(0)
    assert header == 'Authorization: Bearer fixture-ollama-key\n'
print(json.dumps({'data': [{'id': 'authenticated' if header else 'anonymous'}]}))
''')
    curl.chmod(0o755)
    if sys.platform.startswith('linux'):
        secret_tool = root / 'secret-tool'
        secret_tool.write_text('#!' + sys.executable + '\n' + r'''
import os, sys
from pathlib import Path
args = sys.argv[1:]
service = args[args.index('service') + 1]
account = args[args.index('account') + 1]
entry = Path(os.environ['DEVDESK_DOCKER_FIXTURE']) / (service + '-' + account)
if args[0] == 'lookup':
    if not entry.exists():
        sys.exit(1)
    sys.stdout.write(entry.read_text())
elif args[0] == 'store':
    entry.write_text(sys.stdin.read())
else:
    sys.exit(2)
''')
        secret_tool.chmod(0o755)
    git = root / 'git'
    git.write_text('#!' + sys.executable + '\n' + r'''
import os,subprocess,sys
from pathlib import Path
args=sys.argv[1:];real=os.environ['DEVDESK_REAL_GIT']
if 'clone' in args:
    assert args[-2]=='https://github.com/fixture/repository.git'
    parent=Path(args[args.index('-C')+1])
    args[args.index('protocol.file.allow=never')]='protocol.file.allow=always'
    args[-2]=os.environ['DEVDESK_GIT_SOURCE']
    with (Path(os.environ['DEVDESK_DOCKER_FIXTURE'])/'clones').open('a') as f:f.write('clone\n')
    root=Path(os.environ['DEVDESK_DOCKER_FIXTURE'])
    if (root/'require-github-token').exists():
        assert os.environ.get('GH_TOKEN') == 'fixture-valid-token'
    if not (root/'interrupted-clone').exists():
        (root/'interrupted-clone').touch()
        subprocess.run([real,'init','--bare','-q',str(parent/'repository')],check=True)
        subprocess.run([real,'-C',str(parent/'repository'),'config','remote.origin.url','https://github.com/fixture/repository.git'],check=True)
        (parent/'repository'/'preserve-fixture').write_text('must survive reconciliation')
        sys.exit(1)
    result=subprocess.run([real,*args])
    if result.returncode==0:
        subprocess.run([real,'-C',str(parent/'repository'),'config','remote.origin.url','https://github.com/fixture/repository.git'],check=True)
    sys.exit(result.returncode)
if 'fetch' in args:
    assert args[-2]=='origin'
    args[args.index('protocol.file.allow=never')]='protocol.file.allow=always'
    args[-2]=os.environ['DEVDESK_GIT_SOURCE']
    with (Path(os.environ['DEVDESK_DOCKER_FIXTURE'])/'fetches').open('a') as f:f.write('fetch\n')
os.execv(real,[real,*args])
''')
    git.chmod(0o755)
    fixture = root / 'docker'
    fixture.write_text('#!' + sys.executable + '\n' + r'''
import hashlib,json,os,sys,time
from pathlib import Path
root=Path(os.environ['DEVDESK_DOCKER_FIXTURE']);args=sys.argv[1:]
if args[:1]==['run'] and '/bootstrap.mjs' in args:
    mounts={}
    for i,value in enumerate(args):
        if i>0 and args[i-1]=='--mount':
            fields=dict(part.split('=',1) for part in value.split(',') if '=' in part)
            if 'source' in fields and 'target' in fields:
                mounts[fields['target']]=fields['source']
    extra=['--serve'] if '--serve' in args else []
    os.execvp('node',['node',mounts['/bootstrap.mjs'],mounts['/entry.mjs'],*extra])
with (root/'calls').open('a') as f:f.write(json.dumps(args)+'\n')
if args[0]=='rm':sys.exit(0)
if len(args)==5 and args[:3]==['ps','--all','--filter'] and args[3].startswith('label=devdesk.root=') and args[4]=='--quiet':
    sys.exit(0)
if args[0]=='run' and any(arg.startswith('devdesk-model-catalog-') for arg in args):
    route = next(arg.split('=', 1)[1] for arg in args if arg.startswith('DEVDESK_CATALOG_ROUTE='))
    assert all('fixture-deepseek-key' not in arg for arg in args)
    if route == 'zai-coding-cn':
        assert sys.stdin.read() == ''
        models = ('glm-5.3', 'glm-5.3-flash')
    elif route == 'minimax-cn':
        assert sys.stdin.read() == ''
        models = ('MiniMax-M3', 'MiniMax-M3.1-Flash')
    else:
        sys.exit(1)
    print('DEVDESK_DSH_MODELS=' + json.dumps([{'id': model} for model in models]))
    sys.exit(0)
if args[0]=='run':
    for line in sys.stdin:
        request=json.loads(line)
        if 'id' not in request:continue
        result={'thread':{'id':'probe-thread'}} if request['method']=='thread/start' else {}
        print(json.dumps({'id':request['id'],'result':result}),flush=True)
    sys.exit(0)
if args[0]=='info':
    if (root/'offline').exists():sys.exit(1)
    print('linux');sys.exit(0)
if args[:2]==['image','inspect']:
    ref=args[-1];key=hashlib.sha256(ref.encode()).hexdigest()
    file=root/key
    if not file.exists():sys.exit(1)
    print(file.read_text());sys.exit(0)
if args[:2]==['image','tag']:
    source=root/hashlib.sha256(args[2].encode()).hexdigest()
    if not source.exists():sys.exit(1)
    value=json.loads(source.read_text())
    value['tags']=sorted(set(value.get('tags',[])+[args[3]]))
    for ref in [value['id'],*value['tags']]:
        (root/hashlib.sha256(ref.encode()).hexdigest()).write_text(json.dumps(value))
    sys.exit(0)
if args[:2]==['image','rm']:
    target=root/hashlib.sha256(args[2].encode()).hexdigest()
    if not target.exists():sys.exit(1)
    value=json.loads(target.read_text());target.unlink()
    value['tags'].remove(args[2])
    for ref in [value['id'],*value['tags']]:
        (root/hashlib.sha256(ref.encode()).hexdigest()).write_text(json.dumps(value))
    sys.exit(0)
if args[0]=='build':
    context=Path(args[-1]);label=args[args.index('--label')+1]
    assert (context/'Dockerfile').is_file()
    for line in (context/'Dockerfile').read_text().splitlines():
        if line.startswith('COPY '):
            source = json.JSONDecoder().raw_decode(line[5:])[0]
            assert (context/source).is_file(), source
    time.sleep(.3)
    if (root/'fail-build').exists():sys.exit(2)
    digest='sha256:'+hashlib.sha256(label.encode()).hexdigest()
    value=json.dumps({'id':digest,'os':'linux','arch':'arm64','labels':dict([label.split('=',1)]),'tags':[]})
    (root/hashlib.sha256(digest.encode()).hexdigest()).write_text(value)
    print(digest);sys.exit(0)
sys.exit(3)
''')
    fixture.chmod(0o755)
    env = {**os.environ, 'PATH': str(root) + os.pathsep + os.environ['PATH'], 'DEVDESK_DOCKER_FIXTURE': str(root), 'DEVDESK_REAL_GIT': real_git, 'DEVDESK_GIT_SOURCE': str(source), 'DEVDESK_GIT_HEAD': head}
    env.pop('GH_TOKEN', None)
    env.pop('GITHUB_TOKEN', None)
    env['DEVDESK_GITHUB_LOCAL_AUTH'] = 'cli'
    env.pop('DEVDESK_ENV_FILE', None)
    package_path = ROOT / 'tests/fixtures/domain-packages/software-development-current.zip'
    package_archive = base64.b64encode(package_path.read_bytes()).decode()
    with ZipFile(package_path) as package:
        software_defaults = json.loads(package.read('configurations/defaults.json'))
        packaged_sources = [json.loads(package.read(name)) for name in package.namelist()
                            if name.startswith('configurations/') and name.endswith('.json')]
    source_id = lambda row: f"{row['identity']}:{row['revision']}"
    codex_capabilities = {source_id(row): row['harness_ref'] for row in packaged_sources
                          if row.get('type') == 'capability' and row['harness_ref'].startswith('builtin-harness-codex')}
    # The Docker stand-in speaks the Codex handshake, so this scene picks a Codex manager.
    manager = max((row for row in packaged_sources if row.get('type') == 'agent'
        and row['role_ref'] == software_defaults['orchestrator_role_ref']
        and row['capability_ref'] in codex_capabilities), key=lambda row: row['revision'])
    codex_manager, codex_harness = source_id(manager), codex_capabilities[manager['capability_ref']]
    def host_process(dataset, *options, dotenv=None):
        process_env = dict(env)
        if dotenv:
            process_env['DEVDESK_ENV_FILE'] = str(dotenv)
        return subprocess.Popen([str(BINARY), '--data', str(root / dataset), '--port', '0', *options], cwd=root, env=process_env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def launch(dataset, *options, dotenv=None):
        child = host_process(dataset, *options, dotenv=dotenv)
        child.stdout.readline()
        url = child.stdout.readline().strip()
        if not url.startswith('http://127.0.0.1:'):
            child.terminate()
            _, stderr = child.communicate(timeout=10)
            raise AssertionError(f'Host did not open a local listener: {url}\n{stderr}')
        return child, url
    child, url = launch('data-interrupted')
    epoch = None
    try:
        def client():
            opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))
            opener.open(urllib.request.Request(url + '/session', session_body(url), {'Content-Type': 'application/json'}), timeout=10).close()
            return opener
        def raw_rpc(method, params=None):
            request = urllib.request.Request(url + '/rpc', json.dumps({'jsonrpc':'2.0','id':1,'method':method,'params':params or {}}).encode(), {'Content-Type':'application/json'})
            with client().open(request, timeout=20) as response: return json.load(response)
        def activate_software_domain():
            global epoch
            installed = raw_rpc('domain.install', {'archive': package_archive})
            assert 'result' in installed, installed
            current_epoch = raw_rpc('query.domain.active')['result']['epoch']
            activated = raw_rpc('domain.activate', {'digest': installed['result']['digest'], 'epoch': current_epoch})
            assert 'result' in activated, activated
            epoch = raw_rpc('query.domain.active')['result']['epoch']
        def rpc(method, params=None):
            params = dict(params or {})
            if epoch is not None and not method.startswith(('domain.', 'query.domain.', 'runtime.', 'github.')):
                params.setdefault('domain_epoch', epoch)
            return raw_rpc(method, params)
        def assert_github_auth_unchanged(previous):
            current = rpc('github.auth_status')['result']
            assert current['checked_at_ms'] >= previous['checked_at_ms'], current
            assert {**previous, 'checked_at_ms': current['checked_at_ms']} == current, current

        def open_github(command_id, repository):
            return raw_rpc('domain.project.create', {
                'epoch': epoch, 'command_id': command_id, 'title': repository,
                'connection': {'repository': repository, 'mainline': 'main'},
                'reuse_connection': True,
            })
        # Queries and project opening do not prepare any Harness.
        activate_software_domain()
        assert rpc('runtime.preparation_status')['result']['preparations'] == []
        assert rpc('query.runtime_installations')['result']['installations'] == []
        assert_no_harness_docker_calls(root, 'data-interrupted')
        defaults = rpc('query.configuration_defaults')['result']
        # The package also binds older role revisions for its older workflows; a default names the newest.
        newest = {role.rsplit(':', 1)[0]: role for role in sorted(
            software_defaults['role_agent_bindings'], key=lambda role: int(role.rsplit(':', 1)[1]))}
        # An agent follows its newest published revision, which can be ahead of the package's own.
        split = lambda agent: (agent.rsplit(':', 1)[0], int(agent.rsplit(':', 1)[1]))
        assert set(defaults['role_agent_bindings']) == set(newest.values()), defaults['role_agent_bindings']
        for role, agent in defaults['role_agent_bindings'].items():
            declared, bound = split(software_defaults['role_agent_bindings'][role]), split(agent)
            assert bound[0] == declared[0] and bound[1] >= declared[1], (role, declared, bound)
        model = next(row for row in defaults['records'] if row['id'] == defaults['model_ref'])
        configuration = ROOT / 'kernel/core'
        manifest = json.loads((configuration/'manifest.json').read_text())
        packaged_defaults = json.loads((configuration/manifest['defaults']).read_text())
        # An active package's own default comes before the kernel's.
        assert defaults['model_ref'] == software_defaults.get('model_ref', packaged_defaults['model_ref'])
        packaged_models = [json.loads((configuration/name).read_text()) for name in manifest['types']['model']]
        expected_model = next(source for source in packaged_models if f"{source['identity']}:{source['revision']}" == defaults['model_ref'])
        assert model['data'] == expected_model['data']
        opened = open_github('github-open-fixture', 'https://github.com/fixture/repository.git')
        assert 'result' in opened, opened
        github_id = opened['result']['id']
        workspace = rpc('query.workspace', {'project_id':github_id})['result']
        assert workspace['repository_ready'] is False
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            state = rpc('query.repository', {'project_id':github_id})['result']
            if state['operations'][0]['status'] in ['completed','needs_reconciliation']: break
            time.sleep(.1)
        # A partial bare repository is left by the failed first clone. Nothing else
        # in this project is runnable: reconciliation alone must wake the scheduler.
        assert state['operations'][0]['status'] == 'needs_reconciliation', state
        op = state['operations'][0]
        resumed = rpc('repository.reconcile', {'project_id':github_id,'command_id':'resume-clone','target':op['id'],'expected_revision':op['revision'],'payload':{}})
        assert 'result' in resumed, resumed
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            state = rpc('query.repository', {'project_id':github_id})['result']
            op = state['operations'][0]
            if op['status'] == 'completed' or (op['status'] == 'needs_reconciliation' and op['reason'] != 'reconcile_requested'): break
            time.sleep(.1)
        # The person's retry checks whose repository this is, then fetches the missing branch
        # into it. It never clones again and never removes what the first attempt left.
        assert op['status'] == 'completed' and op['receipt']['head'] == head, state
        assert (root/'clones').read_text().splitlines() == ['clone']
        assert (root/'fetches').read_text().splitlines() == ['fetch']
        preserved = Path(workspace['project_data_root']) / 'repository/preserve-fixture'
        assert preserved.read_text() == 'must survive reconciliation'
        child.send_signal(signal.SIGTERM)
        child.communicate(timeout=20)
        assert child.returncode == 0

        # Verify successful onboarding independently, on a fresh dataset. The
        # interrupted dataset is retained; no business status is patched.
        child, url = launch('data')
        activate_software_domain()
        opened = open_github('github-open-ready', 'https://github.com/fixture/repository.git')
        assert 'result' in opened, opened
        github_id = opened['result']['id']
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            state = rpc('query.repository', {'project_id':github_id})['result']
            if state['operations'][0]['status'] in ['completed','needs_reconciliation']: break
            time.sleep(.1)
        assert state['operations'][0]['status'] == 'completed', state
        assert rpc('query.workspace', {'project_id':github_id})['result']['repository_ready'] is True
        assert (root/'fetches').read_text().splitlines() == ['fetch']
        assert preserved.read_text() == 'must survive reconciliation'

        assert state['project']['execution_mode'] == 'live'
        configuration = rpc('query.project_configuration', {'project_id':github_id})['result']['configuration']
        assert configuration is None, 'repository connection must leave configuration reviewable'
        assert rpc('query.workspace', {'project_id':github_id})['result']['configuration_ready'] is False
        assert len(state['worktrees']) == 1 and state['worktrees'][0]['base'] == head
        assert open_github('github-reopen-fixture', 'https://github.com/fixture/repository.git')['result']['id'] == github_id
        assert (root/'clones').read_text().splitlines() == ['clone','clone']
        assert rpc('runtime.preparation_status')['result']['preparations'] == []
        assert rpc('query.runtime_installations')['result']['installations'] == []
        assert_no_harness_docker_calls(root, 'data-interrupted', 'data')
        assert rpc('query.workspace', {'connected_only':True})['result']['total_projects'] == 1

        # A backend-only fixture selects Codex for a discussion. It must prepare that
        # Harness before reporting missing credentials, without sending any model input.
        pid = raw_rpc('domain.project.create', {'epoch': epoch, 'command_id':'preparation-fixture', 'title':'Runtime preparation fixture'})['result']['id']
        revision = rpc('query.workspace', {'project_id':pid})['result']['active_project']['revision']
        agent = codex_manager
        # Pin a shared instance first. This scene measures concurrent runtime
        # preparation, not simultaneous independent catalog publications.
        selected = rpc('agent.instance.create', {'project_id':pid,'command_id':'preparation-agent',
            'payload':{'name':'Runtime preparation fixture','agent_revision_id':agent,'scope':'project:'+pid}})
        assert 'result' in selected, selected
        instance = selected['result']['id']
        def open_session(n):
            return rpc('session.open', {'project_id':pid,'command_id':'open-'+str(n),'target':pid,'expected_revision':revision,
                'payload':{'agent':agent,'agent_instance_id':instance}})
        with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
            results = list(pool.map(open_session, range(4)))
        assert all(r.get('error',{}).get('data',{}).get('code') == 'authentication_required' for r in results), results
        installations = rpc('query.runtime_installations')['result']['installations']
        assert len(installations) == 1 and installations[0]['key']['provider'] == 'codex'
        assert rpc('runtime.prepare', {'provider':'codex'})['result']['id'] == installations[0]['id']
        assert rpc('runtime.prepare_harness', {'id':codex_harness})['result']['id'] == installations[0]['id']
        assert rpc('runtime.prepare_harness', {'id':codex_harness})['result']['id'] == installations[0]['id']
        def codex_materializations():
            targets = rpc('query.permission_resources', {'target_ref':codex_harness})['result']['targets']
            return next(row for row in targets if row['target']['revision_id'] == codex_harness)['materializations']
        materialized = codex_materializations()
        assert len(materialized) == 1 and materialized[0]['installation_id'] == installations[0]['id']
        # Losing the pinned image cannot silently materialize this revision again.
        image = installations[0]['artifact']['image_id']
        import hashlib
        pinned_file = root / hashlib.sha256(image.encode()).hexdigest()
        info = json.loads(pinned_file.read_text())
        managed = 'devdesk/managed-codex:' + installations[0]['recipe_digest'][:24]
        assert info['tags'] == [managed], info
        # A previously created retention tag stays outside the current managed lifecycle.
        legacy = 'devdesk/prepared-codex:' + image.removeprefix('sha256:')
        subprocess.run([str(fixture), 'image', 'tag', image, legacy], env=env, check=True)
        assert rpc('runtime.prepare', {'provider':'codex'})['result']['artifact']['image_id'] == image
        legacy_file = root / hashlib.sha256(legacy.encode()).hexdigest()
        assert json.loads(legacy_file.read_text())['id'] == image
        assert json.loads(pinned_file.read_text())['tags'] == sorted([managed, legacy])
        previous_image = pinned_file.read_bytes();pinned_file.unlink()
        assert 'error' in rpc('runtime.prepare_harness', {'id':codex_harness})
        assert codex_materializations() == materialized
        pinned_file.write_bytes(previous_image)
        calls = [json.loads(line) for line in (root/'calls').read_text().splitlines()]
        assert sum(c[0] == 'build' for c in calls) == 1
        assert sum(c[:2] == ['image','tag'] and c[-1].startswith('devdesk/prepared-') for c in calls) == 1, 'only the fixture creates a legacy tag'
        assert not any('dsh' in ' '.join(c) for c in calls)
        assert rpc('runtime.preparation_status')['result']['preparations'][0]['status'] == 'ready'
        # A different Harness is prepared only when requested; failure creates no installation.
        (root/'fail-build').touch()
        assert 'error' in rpc('runtime.prepare', {'provider':'dsh'})
        assert len(rpc('query.runtime_installations')['result']['installations']) == 1
        (root/'fail-build').unlink()
        dsh = rpc('runtime.prepare', {'provider':'dsh'})
        assert dsh['result']['key']['provider'] == 'dsh', dsh
        assert len(rpc('query.runtime_installations')['result']['installations']) == 2
        # Embedded build contexts are temporary; no source checkout was available to the host.
        assert not list((root/'data'/'runtimes').glob('build-*'))
        (root/'offline').touch()
        offline = rpc('runtime.prepare', {'provider':'codex'})
        assert offline['error']['data']['code'] == 'docker_daemon_unavailable', offline
        assert 'Docker Desktop' in offline['error']['message'], offline
        (root/'offline').unlink()
        assert len(rpc('query.runtime_installations')['result']['installations']) == 2
        assert 'error' in rpc('runtime.prepare', {'provider':'unknown'})
        child.terminate()
        child.communicate(timeout=20)
        assert child.returncode == 0
        (root/'require-github-token').touch()
        file_data = root / 'data-file-auth'
        file_data.mkdir()
        dotenv = file_data / '.env'
        dotenv.touch(mode=0o600)
        fixture_dotenv = ('github-access-token=fixture-valid-token\nminimax-api-key="fixture-minimax-key"\n'
                          'Ollama-API-Key=fixture-ollama-key\n'
                          'GLM_API_KEY=fixture-glm-key\nDEEPSEEK_API_KEY=fixture-deepseek-key\n')
        dotenv.write_text(fixture_dotenv)
        if DEVELOPMENT_DOTENV:
            child, url = launch('data-file-auth', '--prepare-credentials', dotenv=dotenv)
        else:
            rejected = host_process('data-file-auth', '--prepare-credentials', dotenv=dotenv)
            try:
                stdout, stderr = rejected.communicate(timeout=15)
            except subprocess.TimeoutExpired:
                rejected.kill()
                rejected.communicate()
                raise
            assert rejected.returncode != 0 and 'github_auth_required' in stderr, stderr
            assert 'http://127.0.0.1:' not in stdout, stdout
            child, url = launch('data-file-auth', dotenv=dotenv)
        activate_software_domain()
        file_auth = rpc('github.auth_status')['result']
        if DEVELOPMENT_DOTENV:
            assert file_auth['source'] == 'file' and file_auth['status'] == 'connected', file_auth
        else:
            assert file_auth['status'] == 'unconfigured', file_auth
        for harness, provider in [('dsh','minimax-cn'), ('pi','pi-minimax-cn'),
                                  ('opencode','opencode-minimax-cn'), ('mcode','mcode-minimax-cn'),
                                  ('zcode','zcode-zai-coding-cn')]:
            credential = rpc('credentials.status', {'provider': harness, 'model_provider': provider})
            assert 'result' in credential, credential
            assert (credential['result']['storage'] == 'dotenv') == DEVELOPMENT_DOTENV, credential
            assert credential['result']['configured'] == DEVELOPMENT_DOTENV, credential
            assert 'fixture-minimax-key' not in json.dumps(credential)
        for provider in ('ollama', 'pi-ollama', 'opencode-ollama'):
            params = {'model_provider': provider}
            status = rpc('credentials.status', params)['result']
            assert status['storage'] == ('dotenv' if DEVELOPMENT_DOTENV else 'none'), status
            assert 'fixture-ollama-key' not in json.dumps(status)
            if DEVELOPMENT_DOTENV:
                assert rpc('credentials.check', params)['result']['authorized']
            for address, allowed in [(None, True), ('https://ollama.com', True),
                                     ('http://127.0.0.1:11435', False), ('https://ollama.com.example.org', False)]:
                query = {**params, **({'endpoint': address} if address else {})}
                catalog = rpc('models.list', query)['result']
                expected = 'authenticated' if allowed and DEVELOPMENT_DOTENV else 'anonymous'
                assert catalog['models'] == [{'id': expected}], catalog
        for provider in ('deepseek', 'pi-deepseek', 'opencode-deepseek'):
            identity = rpc('query.model_catalog_identity', {'model_provider':provider})['result']
            assert identity['available'] == DEVELOPMENT_DOTENV, identity
            if DEVELOPMENT_DOTENV:
                reply = rpc('models.list', {'model_provider':provider})
                assert 'result' in reply, (provider, reply)
                catalog = reply['result']
                assert catalog['source'] == 'provider_endpoint' and not catalog['inference_verified']
                assert {model['id'] for model in catalog['models']} == {'deepseek-flash','deepseek-v4-pro'}
                flash = next(model for model in catalog['models'] if model['id'] == 'deepseek-flash')
                assert flash['context_window'] == 1048576 and flash['max_output_tokens'] == 393216
        if DEVELOPMENT_DOTENV:
            refused = root / 'deepseek-auth-refused'
            refused.touch()
            failure = rpc('models.list', {'model_provider':'deepseek'})
            assert failure['error']['data']['code'] == 'authentication_required', failure
            refused.unlink()
            prepared = rpc('runtime.prepare', {'provider':'dsh'})
            assert 'result' in prepared, prepared
        if DEVELOPMENT_DOTENV:
            for provider, expected in [('zcode-zai-coding-cn', {'glm-5.3','glm-5.3-flash'}),
                                       ('mcode-minimax-cn', {'MiniMax-M3','MiniMax-M3.1-Flash'})]:
                catalog = rpc('models.list', {'model_provider':provider})['result']
                assert catalog['source'] == 'dsh_runtime'
                assert {model['id'] for model in catalog['models']} == expected
        if DEVELOPMENT_DOTENV:
            dotenv.write_text(fixture_dotenv.replace('fixture-valid-token', 'fixture-invalid-token'))
            assert rpc('github.auth_status')['result']['status'] == 'invalid'
            dotenv.chmod(0o644)
            invalid_file = rpc('github.auth_status')
            assert invalid_file['error']['data']['code'] == 'credential_file_invalid', invalid_file
            print('PASS: development .env supplies GitHub and model connectors, refreshes the official DeepSeek catalog and enforces private file permissions')
        else:
            print('PASS: release ignores .env even when explicitly pointed to a valid credential file')
        if sys.platform.startswith('linux'):
            child.terminate()
            child.communicate(timeout=20)
            assert child.returncode == 0
            (root/'require-github-token').touch()
            child, url = launch('data-auth')
            activate_software_domain()
            status = rpc('github.auth_status')['result']
            assert status['status'] == 'unconfigured', status
            opened = open_github('github-open-auth', 'fixture/repository')
            github_id = opened['result']['id']
            deadline = time.monotonic() + 12
            while time.monotonic() < deadline:
                op = rpc('query.repository', {'project_id':github_id})['result']['operations'][0]
                if op['status'] == 'needs_reconciliation': break
                time.sleep(.1)
            assert op['reason'].startswith('github_auth_required'), op
            original_id = op['id']
            assert (root/'clones').read_text().splitlines() == ['clone','clone']
            rejected = rpc('github.configure_auth', {'expected_revision':status['revision'],'token':'fixture-invalid-token'})
            assert rejected['error']['data']['code'] == 'github_auth_invalid', rejected
            assert_github_auth_unchanged(status)
            saved = rpc('github.configure_auth', {'expected_revision':status['revision'],'token':'fixture-valid-token'})
            assert 'fixture-valid-token' not in json.dumps(saved)
            assert saved['result']['source'] == 'devdesk' and saved['result']['login'] == 'fixture-account', saved
            stale = rpc('github.configure_auth', {'expected_revision':status['revision'],'token':'fixture-valid-token'})
            assert stale['error']['data']['code'] == 'revision_conflict', stale
            assert_github_auth_unchanged(saved['result'])
            reply = rpc('repository.reconcile', {'project_id':github_id,'command_id':'resume-after-auth','target':op['id'],'expected_revision':op['revision'],'payload':{}})
            assert 'result' in reply, reply
            deadline = time.monotonic() + 12
            while time.monotonic() < deadline:
                state = rpc('query.repository', {'project_id':github_id})['result']
                op = state['operations'][0]
                if op['status'] == 'completed' or op['reason'] != 'reconcile_requested': break
                time.sleep(.1)
            assert len(state['operations']) == 1 and op['id'] == original_id and op['status'] == 'completed', state
            assert rpc('query.workspace', {'project_id':github_id})['result']['repository_ready'] is True
            assert (root/'clones').read_text().splitlines() == ['clone','clone','clone']
            print('PASS: GitHub Token validation, replacement revision, credential reuse, same-operation recovery')
        print('PASS: an interrupted clone is resumed in place on retry, never cloned again; fresh clone/worktree/reopen, lazy per-Harness preparation, concurrent reuse, failure/retry, daemon failure, standalone embedded recipes')
    finally:
        child.terminate()
        try: child.wait(timeout=10)
        except subprocess.TimeoutExpired: child.kill(); child.wait()
        if sys.exc_info()[0] is not None:
            if not child.stderr.closed:
                (root/'host-failure.log').write_text(child.stderr.read())
            retained = Path(tempfile.mkdtemp(prefix='devdesk-preparation-failure-'))
            shutil.copytree(root, retained, dirs_exist_ok=True)
            print('Retained failure:', retained, file=sys.stderr)
