#!/usr/bin/env python3
"""Real host HTTP/security/lifecycle checks; all data lives in TemporaryDirectory."""
import base64
import http.client
import http.cookiejar
import json
import os
from pathlib import Path
import re
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import uuid

from pathlib import Path as _Path
import sys as _sys
_sys.path.insert(0, str(_Path(__file__).resolve().parents[1] / "support"))
from host_session import access_payload, session_body

ROOT = Path(__file__).resolve().parents[2]
BINARY = Path(sys.argv[1]).resolve() if len(sys.argv)>1 and not sys.argv[1].startswith('--') else ROOT / 'target/debug/devdesk-host'

def wait_for_shutdown(child, response, started):
    # Require both SSE EOF and a clean exit within the original four-second budget.
    response.read()
    response.close()
    assert child.wait(timeout=max(0, 4 - (time.monotonic() - started))) == 0
    return time.monotonic() - started

def lifecycle_command(req):
    state = json.load(req('/capabilities'))['lifecycle']
    return {'command_id':str(uuid.uuid4()), 'instance_id':state['instance_id'], 'expected_revision':state['revision']}

def build_upgrade_source(directory):
    """Use the current kernel dependencies with an older workflow and Standard."""
    package = Path(directory) / 'upgrade-source'
    shutil.copytree(ROOT / 'plugins/software-development', package,
                    ignore=shutil.ignore_patterns('node_modules', 'dist', '__pycache__'))
    catalog = package / 'catalog'
    defaults = catalog / 'defaults.json'
    refs = json.loads(defaults.read_text())
    manifest = catalog / 'manifest.json'
    index = json.loads(manifest.read_text())
    # Keep this compatibility fixture independent of factory history retention.
    # Prefer a retained revision; otherwise make a separate, unused baseline
    # revision from today's contract and consistently rewrite its references.
    replaced = {}
    # Several Feature revisions may start the same Task workflow. The older pair is
    # one that was really released together, so the Task goes first.
    for kind, key in [('workflow', 'task_workflow_ref'), ('workflow', 'workflow_ref'),
                      ('standard', 'standard_ref')]:
        identity, revision = refs[key].rsplit(':', 1)
        cutoff = int(revision)
        sources = {}
        for name in index['types'][kind]:
            source = json.loads((catalog / name).read_text())
            if source['identity'] == identity:
                sources[int(source['revision'])] = (name, source)
        # A record that names a removed revision would be rewritten below, and then differ
        # from the record of the same revision in the package it is upgraded to.
        retained = [r for r, (name, _) in sources.items() if r < cutoff
                    and not any(f'"{gone}"' in (catalog / name).read_text() for gone in replaced)
                    and (key != 'workflow_ref' or refs['task_workflow_ref'] in (catalog / name).read_text())]
        previous_revision = max(retained) if retained else 1
        assert previous_revision < cutoff
        previous = f'{identity}:{previous_revision}'
        current = refs[key]
        if not retained:
            name, source = sources[cutoff]
            source['revision'] = previous_revision
            (catalog / name).write_text(json.dumps(source, ensure_ascii=False, indent=2) + '\n')
            # A retained Feature may require a Task or Skill revision that was
            # not retained. Do not let it become the newest entry of this
            # synthetic baseline, whose Agent bindings come from today's package.
            for other, (path, _) in sources.items():
                if other != cutoff:
                    replaced[f'{identity}:{other}'] = previous
                    index['types'][kind].remove(path)
                    (catalog / path).unlink()
        else:
            for revision, (name, _) in sources.items():
                if revision > previous_revision:
                    replaced[f'{identity}:{revision}'] = previous
                    index['types'][kind].remove(name)
                    (catalog / name).unlink()
        replaced[current] = previous
        refs[key] = previous
    # A package of that time bound the agents that carried the skills its workflows
    # ask for. Bind the newest retained revision of each default agent that does.
    def sources(kind):
        rows = [json.loads((catalog / name).read_text()) for name in index['types'][kind]]
        return {f"{row['identity']}:{row['revision']}": row for row in rows}
    agents, capabilities, required = sources('agent'), sources('capability'), {}
    def collect(value):
        if isinstance(value, dict):
            role = value.get('role_ref') or (value.get('executor') or {}).get('role_ref')
            if role and value.get('required_skill_refs'):
                required.setdefault(role, set()).update(value['required_skill_refs'])
            for item in value.values():
                collect(item)
        elif isinstance(value, list):
            for item in value:
                collect(item)
    for reference, row in sources('workflow').items():
        if reference in refs.values():
            collect(row['data'])
    def older_agent(agent, skills):
        """The package no longer ships an agent with these skills: make the revision before today's."""
        older = {skill.rsplit(':', 1)[0]: skill for skill in skills}
        capability = capabilities[agent['capability_ref']]
        carried = [older.pop(skill.rsplit(':', 1)[0], skill) for skill in capability['skills']]
        assert not older, (agent['identity'], older)
        reference = None
        for kind, row, change in [('capability', capability, {'skills': carried}), ('agent', agent, {})]:
            row = {**row, **change, 'revision': row['revision'] - 1}
            if kind == 'agent':
                row['capability_ref'] = reference
            reference = f"{row['identity']}:{row['revision']}"
            assert row['revision'] > 0 and reference not in {**agents, **capabilities}
            name = f"{index['types'][kind][0].rsplit('/', 1)[0]}/upgrade-source-{row['identity']}.json"
            (catalog / name).write_text(json.dumps(row, ensure_ascii=False, indent=2) + '\n')
            index['types'][kind].append(name)
        return reference
    for role, agent in refs['role_agent_bindings'].items():
        if agent not in agents:
            continue  # A kernel agent.
        fitting = [reference for reference, row in agents.items()
                   if row['identity'] == agents[agent]['identity']
                   and required.get(role, set()) <= set(capabilities[row['capability_ref']]['skills'])]
        refs['role_agent_bindings'][role] = (max(fitting, key=lambda r: int(r.rsplit(':', 1)[1])) if fitting
                                             else older_agent(agents[agent], required[role]))
    def replace_refs(value):
        if isinstance(value, str):
            return replaced.get(value, value)
        if isinstance(value, list):
            changed = [replace_refs(item) for item in value]
            # Two removed revisions can name the same older one.
            return changed if changed == value else [
                item for at, item in enumerate(changed) if item not in changed[:at]]
        if isinstance(value, dict):
            return {replaced.get(key, key): replace_refs(item) for key, item in value.items()}
        return value
    for base in [catalog, package / 'entity-types']:
        for path in base.rglob('*.json'):
            path.write_text(json.dumps(replace_refs(json.loads(path.read_text())), ensure_ascii=False, indent=2) + '\n')
    manifest.write_text(json.dumps(index, indent=2) + '\n')
    defaults.write_text(json.dumps(refs, indent=2) + '\n')
    descriptor = package / 'domain.json'
    metadata = replace_refs(json.loads(descriptor.read_text()))
    metadata['version'] = '0.0.0'
    descriptor.write_text(json.dumps(metadata, ensure_ascii=False, indent=2) + '\n')
    sdk = ROOT / 'sdk/domain'
    cli = ['node', str(sdk / 'cli/devdesk-domain.mjs')]
    env = {**os.environ, 'DEVDESK_PYTHON': sys.executable}
    subprocess.run([*cli, 'check', package, '--sdk', sdk, '--write'], env=env, check=True)
    archive = Path(directory) / 'software-development-upgrade-source.zip'
    subprocess.run([*cli, 'build', package, '--sdk', sdk, '--out', archive, '--no-ui'], env=env, check=True)
    return archive, refs['workflow_ref']

def run():
    with tempfile.TemporaryDirectory(prefix='devdesk-http-') as directory:
        binary = BINARY
        web_dir = ROOT / "web/dist/core"
        if '--standalone' in sys.argv:
            binary = Path(directory) / 'devdesk-host'
            shutil.copy2(BINARY, binary)
            web_dir = shutil.copytree(web_dir, Path(directory) / "web")
        # This test covers the HTTP boundary; fail closed if a workflow asks for
        # external infrastructure. Never build images or contact GitHub here; only the
        # domain worker's local describe/invoke protocol runs directly through Node.
        commands = Path(directory) / 'commands'
        commands.mkdir()
        gh = commands / 'gh'
        gh.write_text('#!/bin/sh\nexit 1\n')
        gh.chmod(0o755)
        docker = commands / 'docker'
        docker.write_text('#!' + sys.executable + '\n' + r'''
import os, sys
args = sys.argv[1:]
if args[:1] == ['run'] and '/bootstrap.mjs' in args:
    mounts = {}
    for i, value in enumerate(args):
        if i > 0 and args[i - 1] == '--mount':
            fields = dict(part.split('=', 1) for part in value.split(',') if '=' in part)
            if 'source' in fields and 'target' in fields:
                mounts[fields['target']] = fields['source']
    extra = ['--serve'] if '--serve' in args else []
    os.execvp('node', ['node', mounts['/bootstrap.mjs'], mounts['/entry.mjs'], *extra])
sys.exit(1)
''')
        docker.chmod(0o755)
        env = {**os.environ, 'PATH': str(commands) + os.pathsep + os.environ['PATH']}
        env.pop('DEVDESK_ACCESS_TOKEN', None)
        dataset = Path(directory) / '中文 data set'
        host_args = [str(binary), '--data', str(dataset), '--port', '0', '--web-dir', str(web_dir)]
        child = subprocess.Popen(host_args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, cwd=directory, env=env)
        try:
            child.stdout.readline()
            url = child.stdout.readline().strip()
            assert url.startswith('http://127.0.0.1:')
            authority = url.removeprefix('http://')
            cookies = http.cookiejar.CookieJar()
            client = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(cookies))
            def req(path, data=None, extra=None, authenticated=True):
                body = json.dumps(data).encode() if data is not None else None
                request = urllib.request.Request(url + path, body, {'Content-Type':'application/json', **(extra or {})})
                try:
                    return (client.open(request, timeout=10) if authenticated else urllib.request.urlopen(request, timeout=10))
                except urllib.error.HTTPError as error:
                    return error
            for endpoint in ['/rpc','/events','/artifacts/unknown']:
                assert req(endpoint, {} if endpoint=='/rpc' else None, authenticated=False).status==401
            assert req('/', extra={'Host':'evil.invalid'}, authenticated=False).status==403
            assert req('/').status==200
            assert len(cookies) == 0
            assert req('/session', {}).status == 401
            assert req('/session', access_payload(url)).status == 200
            html = req('/').read().decode()
            assert '<div id="root"></div>' in html
            assets = re.findall(r'(?:src|href)="(?:\.)?(/assets/[^\"]+)"', html)
            assert any(path.endswith('.js') for path in assets), assets
            assert any(path.endswith('.css') for path in assets), assets
            for path in assets:
                with req(path) as asset:
                    assert asset.status == 200
                    assert len(asset.read()) > 100
                    assert 'text/html' not in asset.headers['Content-Type']
            capabilities = json.load(req('/capabilities'))
            assert capabilities['execution_mode'] == 'live'
            assert capabilities['platform']['macos'] == 'runtime_verified_by_reports'
            assert capabilities['runtime']['os'] in ('macos', 'linux')
            # A second host must not acquire the same dataset, including a path
            # containing Unicode and spaces. It must not disturb the first host.
            locked = subprocess.run([str(binary), '--data', str(dataset), '--port', '0'], cwd=directory, capture_output=True, text=True, timeout=10)
            assert locked.returncode != 0, locked
            assert 'lock' in locked.stderr.lower() or '锁' in locked.stderr, locked.stderr
            assert req('/rpc', {}, {'Origin':'http://evil.invalid'}).status==403
            def rpc(method, params):
                result = json.load(req('/rpc', {'jsonrpc':'2.0','id':1,'method':method,'params':params}))
                assert 'error' not in result, result
                return result['result']
            assert rpc('query.workspace', {})['repository_ready'] is False
            core_project = rpc('project.create', {
                'command_id': 'same-storage-title',
                'payload': {'title': 'Shared parent'},
            })['id']
            assert (dataset / 'core/projects' / core_project / 'project.sqlite3').is_file()
            assert (dataset / 'core/credentials').is_dir()
            intake_package = dataset.parent / (dataset.name + '-fixture.zip')
            subprocess.run([sys.executable, ROOT / 'tests/fixtures/intake/build.py', intake_package], check=True)
            intake = rpc('domain.install', {'archive': base64.b64encode(intake_package.read_bytes()).decode()})
            intake_epoch = rpc('domain.activate', {
                'digest': intake['digest'], 'epoch': rpc('query.domain.active', {})['epoch'],
            })['epoch']
            parent = str(dataset.resolve())
            intake_storage = rpc('query.domain.storage', {'epoch': intake_epoch})
            assert intake_storage['data_root'] == str(Path(parent) / 'intake-register')
            rpc('domain.storage.configure', {
                'epoch': intake_epoch, 'expected_revision': intake_storage['revision'], 'data_root': parent,
            })
            intake_project = rpc('domain.project.create', {
                'epoch': intake_epoch, 'command_id': 'same-storage-title', 'title': 'Shared parent',
            })['id']
            assert intake_project != core_project
            assert (dataset / 'intake-register/projects' / intake_project / 'project.sqlite3').is_file()
            assert [row['id'] for row in rpc('query.project_directory', {'domain_epoch': intake_epoch})['projects']] == [intake_project]
            # The engineering content a project needs belongs to a domain package. The one
            # the workbench runs on is installed as a user installs it; from here on a
            # call carries the active epoch, and a project is opened through the package,
            # as the workbench's own request does.
            package, previous_workflow = build_upgrade_source(directory)
            installed = rpc('domain.install', {'archive': base64.b64encode(package.read_bytes()).decode()})
            rpc('domain.activate', {'digest': installed['digest'], 'epoch': rpc('query.domain.active', {})['epoch']})
            epoch = rpc('query.domain.active', {})['epoch']
            kernel_rpc = rpc
            software_storage = kernel_rpc('query.domain.storage', {'epoch': epoch})
            assert software_storage['data_root'] == str(Path(parent) / 'software-development')
            kernel_rpc('domain.storage.configure', {
                'epoch': epoch, 'expected_revision': software_storage['revision'], 'data_root': parent,
            })
            alias_parent = Path(directory) / 'storage alias'
            alias_parent.mkdir()
            (alias_parent / 'software-development').symlink_to(
                dataset / 'intake-register', target_is_directory=True,
            )
            refused = json.load(req('/rpc', {
                'jsonrpc': '2.0', 'id': 1, 'method': 'domain.storage.configure',
                'params': {'epoch': epoch, 'expected_revision': software_storage['revision'],
                           'data_root': str(alias_parent)},
            }))
            assert 'error' in refused, refused
            assert kernel_rpc('query.domain.storage', {'epoch': epoch}) == software_storage
            assert kernel_rpc('query.project_directory', {'domain_epoch': epoch})['projects'] == []
            def rpc(method, params):
                if method == 'project.create':
                    payload, params, method = params['payload'], {'command_id': params['command_id']}, 'domain.project.create'
                    params |= {'epoch': epoch, 'title': payload['title']}
                    if payload.get('repository'):
                        params['connection'] = {'repository': payload['repository'], 'mainline': payload.get('mainline', 'main')}
                return kernel_rpc(method, {**params, 'domain_epoch': epoch})
            defaults = rpc('query.settings', {})
            assert defaults['global_concurrency'] == 32
            assert defaults['default_project_concurrency'] == 8
            def settings_command(payload, command_id):
                versions = rpc('query.settings', {})['versions']
                return {'command_id':command_id, 'preconditions':[v for v in versions if v['resource']['id'] in payload], 'payload':payload}
            unguarded = json.load(req('/rpc', {'jsonrpc':'2.0','id':2,'method':'settings.update',
                'params':{'command_id':'unguarded-settings','payload':{'default_harness':'dsh'}}}))
            assert unguarded['error']['data']['code'] == 'precondition_required', unguarded
            preferences = rpc('query.runtime_installations', {})
            assert preferences['default_harness'] == 'codex' and preferences['installations'] == []
            rpc('settings.update', settings_command({'default_harness':'dsh'}, 'settings-dsh'))
            assert rpc('query.workspace', {})['default_harness'] == 'dsh'
            invalid = json.load(req('/rpc', {'jsonrpc':'2.0','id':2,'method':'settings.update','params':settings_command({'default_harness':'codex','global_concurrency':0}, 'settings-invalid')}))
            assert 'error' in invalid
            assert rpc('query.workspace', {})['default_harness'] == 'dsh'
            rpc('settings.update', settings_command({'default_harness':'codex'}, 'settings-codex'))
            project = rpc('project.create', {'command_id':'same-id','payload':{'title':'HTTP 持久化'}})
            assert project == rpc('project.create', {'command_id':'same-id','payload':{'title':'HTTP 持久化'}})
            assert len(rpc('query.workspace', {})['projects'])==1
            pid = project['id']
            db_a = dataset / 'software-development/projects' / pid / 'project.sqlite3'
            assert db_a.is_file()
            assert (dataset / 'core/global.sqlite3').is_file()
            assert (dataset / 'core/domain-packages.sqlite3').is_file()
            assert not (dataset / 'global.sqlite3').exists()
            assert not (dataset / 'projects').exists()
            assert not (dataset / 'project.sqlite3').exists()
            def configure(project_id):
                defaults = rpc('query.domain.active', {})['defaults']
                workspace = rpc('query.workspace', {'project_id':project_id})
                rpc('project.configuration.update', {'project_id':project_id,'command_id':'configure-'+project_id,'target':project_id,'expected_revision':workspace['active_project']['revision'],'payload':{'workflow_ref':defaults['workflow_ref'],'role_agent_bindings':defaults['role_agent_bindings'],'test_configuration':{'language':'JavaScript protocol fixture','independent_runner':'node_test','regression':{'runner':'node_test','files':['tests/fixture.test.mjs'],'image':'sha256:'+'a'*64,'timeout_seconds':30}}}})
                return defaults
            defaults_a = configure(pid)
            initial = rpc('query.project_configuration', {'project_id':pid,'view':'selection'})['configuration']
            assert initial['data']['orchestration'] == defaults_a['orchestration'] == {'mode':'agent-auto'}
            feature_a_id = str(uuid.uuid4())
            feature_a = rpc('domain.entity.put', {'epoch':epoch,'project_id':pid,'entity_id':feature_a_id,'type_ref':'software-development.feature:1','command_id':'same-feature-id','expected_revision':0,'data':{'title':'仅属于 A'},'relations':{}})
            rpc('domain.workflow.start', {'epoch':epoch,'project_id':pid,'entity_id':feature_a['id'],'expected_revision':feature_a['revision'],'workflow_ref':defaults_a['workflow_ref'],'command_id':'start-feature-a','mode':'rust','inputs':{}})
            deadline = time.monotonic() + 5
            while rpc('query.workflow_instance', {'project_id':pid,'owner_id':feature_a['id']})['record']['data']['status'] == 'queued':
                assert time.monotonic() < deadline, 'Feature runtime did not start'
                time.sleep(.05)
            proj_rev = rpc('query.workspace', {'project_id':pid})['active_project']['revision']
            doc_a = rpc('document.revise', {'project_id':pid,'command_id':'a-doc','target':pid,'expected_revision':proj_rev,'payload':{'kind':'requirement','title':'A 需求','body':'A 的独立产物'}})
            view_a = rpc('query.workspace', {'project_id':pid})
            assert view_a['active_project']['concurrency'] == 8
            with sqlite3.connect(db_a) as project_db:
                artifact_a = project_db.execute('SELECT artifact_id FROM documents WHERE id=?', (doc_a['id'],)).fetchone()[0]
            rpc('settings.update', settings_command({'global_concurrency':7,'default_project_concurrency':11}, 'settings-concurrency'))
            assert project == rpc('project.create', {'command_id':'same-id','payload':{'title':'HTTP 持久化'}})
            assert rpc('query.workspace', {'project_id':pid})['active_project']['concurrency'] == 8
            project_b = rpc('project.create', {'command_id':'create-b','payload':{'title':'项目 B'}})['id']
            configure(project_b)
            feature_b_id = str(uuid.uuid4())
            feature_b = rpc('domain.entity.put', {'epoch':epoch,'project_id':project_b,'entity_id':feature_b_id,'type_ref':'software-development.feature:1','command_id':'same-feature-id','expected_revision':0,'data':{'title':'仅属于 B'},'relations':{}})
            assert feature_a != feature_b
            view_b = rpc('query.workspace', {'project_id':project_b})
            assert view_b['active_project_id'] == project_b
            entities_b = rpc('query.domain.entities', {'epoch':epoch,'project_id':project_b,'types':['software-development.feature:1']})['records']
            assert len(entities_b) == 1 and entities_b[0]['data']['title'] == '仅属于 B'
            assert rpc('query.workspace', {})['active_project_id'] is None
            assert req('/events?project_id=missing-project').status == 409
            retired = json.load(req('/rpc', {'jsonrpc':'2.0','id':2,'method':'project.open',
                'params':{'command_id':'retired-open','target':pid,'payload':{}}}))
            assert retired['error']['data']['code'] == 'method_not_found', retired
            assert req('/artifacts/' + artifact_a + '?project_id=' + project_b + '&domain_epoch=' + str(epoch)).status == 404
            assert rpc('query.workspace', {'project_id':pid})['active_project_id'] == pid
            original = rpc('query.workspace', {'project_id':pid})['active_project']
            rpc('project.update', {'project_id':pid,'command_id':'independent-a','target':pid,
                'expected_revision':original['revision'],'payload':{'concurrency':3}})
            assert rpc('query.workspace', {'project_id':project_b})['active_project']['concurrency'] == 11
            assert not (dataset / 'runtime.json').exists()
            with sqlite3.connect(dataset / 'core/global.sqlite3') as global_db:
                assert json.loads(global_db.execute("SELECT value FROM settings WHERE key='global_concurrency'").fetchone()[0]) == 7
                assert not global_db.execute("SELECT name FROM sqlite_master WHERE name IN ('projects','features','runs','deliveries')").fetchall()
            for project_id in [pid, project_b]:
                with sqlite3.connect(dataset / 'software-development/projects' / project_id / 'project.sqlite3') as project_db:
                    assert project_db.execute('SELECT id FROM projects').fetchall() == [(project_id,)]
                    assert not project_db.execute("SELECT name FROM sqlite_master WHERE name IN ('features','tasks')").fetchall()
                    assert project_db.execute("SELECT count(*) FROM governance_records WHERE type='domain_entity'").fetchone()[0] == 1
                    assert not project_db.execute('PRAGMA foreign_key_check').fetchall()
            assert rpc('domain.entity.put', {'epoch':epoch,'project_id':pid,'entity_id':feature_a_id,'type_ref':'software-development.feature:1','command_id':'same-feature-id','expected_revision':0,'data':{'title':'仅属于 A'},'relations':{}}) == feature_a
            assert req('/artifacts/' + artifact_a + '?project_id=' + pid + '&domain_epoch=' + str(epoch)).read().decode() == 'A 的独立产物'
            # SSE is pinned to the project selected when connecting; its cursor is namespaced.
            cookie_header = '; '.join(f'{c.name}={c.value}' for c in cookies)
            latest_a = max(e['id'] for e in rpc('query.events', {'project_id':pid}))
            old_stream = http.client.HTTPConnection(authority, timeout=2)
            old_stream.request('GET', '/events?project_id=' + pid + '&cursor=' + str(latest_a) + '&domain_epoch=' + str(epoch), headers={'Cookie':cookie_header})
            old_response = old_stream.getresponse()
            assert old_response.status == 200
            rpc('domain.entity.put', {'epoch':epoch,'project_id':project_b,'entity_id':str(uuid.uuid4()),'type_ref':'software-development.feature:1','command_id':'b-event','expected_revision':0,'data':{'title':'只通知 B'},'relations':{}})
            old_stream.sock.settimeout(0.3)
            try:
                leaked = old_response.readline()
                raise AssertionError(f'Inactive SSE leaked a different project event: {leaked!r}')
            except TimeoutError:
                pass
            finally:
                old_response.close()
                old_stream.close()
            scoped_stream = http.client.HTTPConnection(authority, timeout=2)
            scoped_stream.request('GET', '/events?project_id=' + project_b + '&domain_epoch=' + str(epoch), headers={'Cookie':cookie_header,'Last-Event-ID':pid+':999999'})
            scoped_response = scoped_stream.getresponse()
            assert scoped_response.readline().decode().strip().startswith('id: ' + project_b + ':')
            scoped_response.close()
            scoped_stream.close()
            assert req('/artifacts/unknown').status==404
            # SSE stays connected while the host shuts down.
            stream = http.client.HTTPConnection(authority, timeout=2)
            stream.request('GET', '/events', headers={'Cookie':'; '.join(f'{c.name}={c.value}' for c in cookies)})
            response = stream.getresponse()
            assert response.status==200
            started = time.monotonic()
            assert json.load(req('/shutdown', lifecycle_command(req)))['ok']
            http_shutdown = wait_for_shutdown(child, response, started)
            stream.close()
            child.stdout.close()
            child.stderr.close()
            child = subprocess.Popen(host_args,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,cwd=directory,env=env)
            child.stdout.readline()
            url=child.stdout.readline().strip()
            client.open(urllib.request.Request(url + "/session", session_body(url),
                {"Content-Type": "application/json"}), timeout=10).close()
            assert [row['id'] for row in kernel_rpc('query.project_directory', {})['projects']] == [core_project]
            assert intake_project not in {row['id'] for row in rpc('query.project_directory', {})['projects']}
            assert (dataset / 'intake-register/projects' / intake_project / 'project.sqlite3').is_file()
            assert rpc('query.workspace', {})['active_project_id'] is None
            restored = rpc('query.workspace', {'project_id':pid})
            assert restored['projects'][0]['title']=='HTTP 持久化'
            assert restored['active_project_id'] == pid
            assert restored['global_concurrency'] == 7
            assert restored['default_project_concurrency'] == 11
            assert restored['active_project']['concurrency'] == 3
            assert len(rpc('query.domain.entities', {'epoch':epoch,'project_id':pid,'types':['software-development.feature:1']})['records']) == 1
            doomed_id, child_id = str(uuid.uuid4()), str(uuid.uuid4())
            doomed_put = {'epoch':epoch,'project_id':pid,'entity_id':doomed_id,
                          'type_ref':'software-development.feature:1','command_id':'purge-fixture-create',
                          'expected_revision':0,'data':{'title':'可永久删除的 Feature'}}
            doomed = rpc('domain.entity.put', doomed_put)
            child_entity = rpc('domain.entity.put', {'epoch':epoch,'project_id':pid,'entity_id':child_id,
                'type_ref':'software-development.task:1','command_id':'purge-fixture-child',
                'expected_revision':0,'data':{'key':'purge-task','title':'待删除的 Task','instructions':'fixture',
                                              'dependencies':[],'scope':'fixture'},'relations':{'feature':[doomed_id]}})
            assert child_entity['id'] == child_id
            successor_id = str(uuid.uuid4())
            rpc('domain.entity.put', {**doomed_put,'entity_id':successor_id,'command_id':'purge-fixture-successor',
                'data':{'title':'独立保留的后继 Feature'},'relations':{'predecessor':[doomed_id]}})
            override = {'epoch':epoch,'project_id':pid,'entity_id':doomed_id,
                'expected_revision':doomed['revision'],'work_configuration_ref':initial['id'],
                'command_id':'purge-fixture-workflow','mode':'manual','inputs':{}}
            doomed_workflow = rpc('domain.workflow.start', override)['execution_id']
            assert rpc('domain.workflow.start', override)['execution_id'] == doomed_workflow
            conflict = json.load(req('/rpc', {'jsonrpc':'2.0','id':1,'method':'domain.workflow.start',
                                     'params':{**override,'mode':'rust'}}))
            assert conflict['error']['data']['code'] == 'invalid_params', conflict
            frozen = rpc('query.work_configuration', {'project_id':pid,'owner_id':doomed_id,'view':'selection'})['configuration']
            assert frozen['data']['orchestration'] == {'mode':'manual'}
            assert frozen['data']['source_configuration_ref'] == initial['id']
            assert rpc('query.project_configuration', {'project_id':pid,'view':'selection'})['configuration'] == initial
            # Seed a historical output in the isolated dataset and create a real local
            # worktree. The test never connects to a remote repository.
            output_id, artifact_id = str(uuid.uuid4()), str(uuid.uuid4())
            relative = f'artifacts/project-{pid}/root/workflow-outputs/{artifact_id}.json'
            output_path = db_a.parent / relative
            output_path.parent.mkdir(parents=True, exist_ok=True)
            output_path.write_text('{}')
            with sqlite3.connect(db_a) as project_db:
                project_db.execute('INSERT INTO artifacts VALUES(?,?,?,?,?,?)',
                    (artifact_id, relative, 'a'*64, 'application/json', 'human', pid))
                project_db.execute('''INSERT INTO governance_records
                    (id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at)
                    VALUES(?,?,?,?,?,1,?,'{}',?,1,1,1)''',
                    (output_id,'workflow_output',doomed_workflow,json.dumps('project:'+pid),'purge fixture','a'*64,
                     json.dumps({'artifact_id':artifact_id,'root_instance_id':doomed_workflow})))
            experience_id, directory_id = str(uuid.uuid4()), str(uuid.uuid4())
            with sqlite3.connect(db_a) as project_db:
                project_db.execute('''INSERT INTO governance_records
                    (id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at)
                    VALUES(?,?,?,?,?,1,?,'{}',?,1,1,1)''',
                    (experience_id,'experience',output_id,json.dumps('project:'+pid),'purge fixture','a'*64,
                     json.dumps({'workflow_instance_id':doomed_workflow,'project_id':pid,
                                 'agent_instance_id':str(uuid.uuid4()),'snapshot_id':output_id})))
            with sqlite3.connect(dataset / 'core/global.sqlite3') as global_db:
                global_db.execute('''INSERT INTO governance_records
                    (id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at)
                    VALUES(?,?,?,?,?,1,?,'{}',?,1,1,1)''',
                    (directory_id,'experience_directory',experience_id,json.dumps('project:'+pid),'purge fixture','a'*64,
                     json.dumps({'source_id':experience_id,'value':{'project_id':pid,'snapshot_id':output_id}})))
            local_repo = db_a.parent / 'repository'
            subprocess.run(['git','init','--bare',str(local_repo)], check=True, capture_output=True)
            def git(*args, stdin=None):
                return subprocess.run(['git','-C',str(local_repo),'-c','user.name=Fixture',
                    '-c','user.email=fixture@localhost','-c','commit.gpgSign=false',*args],
                    input=stdin,text=True,check=True,capture_output=True).stdout.strip()
            tree = git('mktree',stdin='')
            base = git('commit-tree',tree,'-m','fixture')
            git('update-ref','refs/heads/main',base)
            branch = f'devdesk/features/{doomed_id}'
            git('update-ref','refs/heads/'+branch,base)
            owned_tree = db_a.parent / 'execution/worktrees/features' / doomed_id
            owned_tree.parent.mkdir(parents=True,exist_ok=True)
            git('worktree','add',str(owned_tree),branch)
            (owned_tree / 'untracked.txt').write_text('owned scratch data')
            checkpoint = str(uuid.uuid4())
            journal = db_a.parent / 'execution/git-operations' / f'checkpoint-{checkpoint}.json'
            journal.parent.mkdir(parents=True,exist_ok=True)
            journal.write_text(json.dumps({'kind':'checkpoint','action':{'context':{'source':{'owner':doomed_id}}}}))
            git('update-ref',f'refs/devdesk/snapshots/{checkpoint}',base)
            purge = {'epoch':epoch,'project_id':pid,'entity_id':doomed_id,'expected_revision':doomed['revision'],
                     'command_id':'purge-fixture-delete','type_ref':'software-development.feature:1',
                     'child_type_ref':'software-development.task:1','child_relation':'feature'}
            assert rpc('domain.entity.purge', purge) == {'id':doomed_id,'deleted':True}
            assert rpc('domain.entity.purge', purge) == {'id':doomed_id,'deleted':True}
            assert not output_path.exists() and not owned_tree.exists()
            assert git('for-each-ref','--format=%(refname)','refs/heads') == 'refs/heads/main'
            assert not journal.exists() and not git('for-each-ref','--format=%(refname)','refs/devdesk/snapshots')
            remaining = rpc('query.domain.entities', {'epoch':epoch,'project_id':pid,
                'types':['software-development.feature:1','software-development.task:1']})['records']
            assert {e['id'] for e in remaining} == {feature_a_id,successor_id}
            assert next(e for e in remaining if e['id']==successor_id)['relations']['predecessor'] == []
            with sqlite3.connect(dataset / 'core/global.sqlite3') as global_db:
                assert not global_db.execute("SELECT id FROM governance_records WHERE type='experience_directory' AND json_extract(data,'$.source_id')=?", (experience_id,)).fetchall()
            raw = json.load(req('/rpc', {'jsonrpc':'2.0','id':2,'method':'domain.entity.put',
                'params':{**doomed_put,'domain_epoch':epoch}}))
            assert raw['error']['data']['code'] == 'not_found', raw
            with sqlite3.connect(db_a) as project_db:
                assert not project_db.execute('SELECT id FROM artifacts WHERE id=?', (artifact_id,)).fetchall()
                assert project_db.execute('SELECT count(*) FROM workflow_display_headers WHERE instance_id=?', (doomed_workflow,)).fetchone()[0] == 0
                for identity in (doomed_id,child_id,doomed_workflow):
                    assert not project_db.execute('SELECT id FROM governance_records WHERE instr(data,?)>0', (identity,)).fetchall()
                assert not project_db.execute('PRAGMA foreign_key_check').fetchall()
            assert req('/artifacts/' + artifact_a + '?project_id=' + pid + '&domain_epoch=' + str(epoch)).read().decode() == 'A 的独立产物'
            # The package directory and the persisted project catalog are distinct.
            # Upgrading an installed package must allow a start on the new workflow
            # from the existing project without opening the project again.
            feature_type = 'software-development.feature:1'
            def draft(label):
                return rpc('domain.entity.put', {'epoch':epoch,'project_id':pid,'entity_id':str(uuid.uuid4()),
                    'type_ref':feature_type,'command_id':str(uuid.uuid4()),'expected_revision':0,'data':{'title':label}})
            old_draft = draft('升级前创建的草稿')
            unconfigured_legacy = rpc('project.create', {'command_id': 'http-project-before-upgrade',
                'payload': {'title': '升级后首次保存项目配置'}})['id']
            previous_ref = defaults_a['workflow_ref']
            original_run = rpc('query.workflow_instance', {'project_id':pid,'owner_id':feature_a_id})
            assert previous_ref == previous_workflow
            upgrade = ROOT / 'target/web/software-development.zip'
            upgraded = rpc('domain.install', {'archive':base64.b64encode(upgrade.read_bytes()).decode()})
            active = rpc('domain.activate', {'epoch':epoch,'digest':upgraded['digest'],'force':True})
            epoch = active['epoch']
            reference = active['defaults']['workflow_ref']
            assert reference != previous_ref
            assert any(source['id'] == reference for source in active['sources'])
            standard = active['defaults']['standard_ref']
            legacy_workspace = rpc('query.workspace', {'project_id': unconfigured_legacy})
            legacy_database = Path(legacy_workspace['project_database'])
            with sqlite3.connect(legacy_database) as project_db:
                assert project_db.execute('SELECT 1 FROM source_definitions WHERE reference=?', (standard,)).fetchone() is None
            defaults = active['defaults']
            preview = rpc('query.project_standard_preview', {'project_id': unconfigured_legacy,
                'standard_ref': standard, 'harness_permission_ref': defaults['harness_permission_ref'],
                'standard_overrides': [], 'view': 'summary'})
            with sqlite3.connect(legacy_database) as project_db:
                assert project_db.execute('SELECT 1 FROM source_definitions WHERE reference=?', (standard,)).fetchone() is None
            update = {'project_id': unconfigured_legacy, 'target': unconfigured_legacy,
                'command_id': 'http-save-legacy-project-with-current-standard',
                'expected_revision': legacy_workspace['active_project']['revision'], 'payload': {
                    'standard_ref': standard, 'standard_overrides': [], 'standard_preview_hash': preview['preview_hash'],
                    'orchestration': defaults['orchestration'], 'role_agent_bindings': defaults['role_agent_bindings'],
                    'harness_permission_ref': defaults['harness_permission_ref'], 'sandbox_ref': defaults['sandbox_ref'],
                    'sandbox_permission_ref': defaults['sandbox_permission_ref'],
                }}
            saved = rpc('project.configuration.update', update)
            assert rpc('project.configuration.update', update) == saved
            recorded = rpc('query.project_configuration', {'project_id': unconfigured_legacy, 'view': 'selection'})['configuration']
            assert recorded['id'] == saved['id'] and recorded['data']['standard_ref'] == standard
            assert recorded['data']['role_agent_bindings'] == defaults['role_agent_bindings']
            assert rpc('query.workflow', {'project_id':pid,'id':reference})['id'] == reference
            with sqlite3.connect(db_a) as project_db:
                assert project_db.execute('SELECT 1 FROM source_definitions WHERE reference=?', (reference,)).fetchone() is None
            new_draft = draft('升级后创建的草稿')
            for feature in (old_draft, new_draft):
                launch = {'epoch':epoch,'project_id':pid,'entity_id':feature['id'],'expected_revision':feature['revision'],
                          'command_id':str(uuid.uuid4()),'mode':'manual','workflow_ref':reference,'inputs':{}}
                started_work = rpc('domain.workflow.start', launch)
                assert rpc('domain.workflow.start', launch) == started_work
                chosen = rpc('query.work_configuration', {'project_id':pid,'owner_id':feature['id'],'view':'selection'})
                assert chosen['configuration']['data']['workflow_ref'] == reference
            after = rpc('query.workflow_instance', {'project_id':pid,'id':original_run['record']['id']})
            assert after['runtime']['active_plan_revision_id'] == original_run['runtime']['active_plan_revision_id']
            with sqlite3.connect(db_a) as project_db:
                assert project_db.execute('SELECT count(*) FROM source_definitions WHERE reference IN (?,?)',
                    (reference,previous_ref)).fetchone()[0] == 2
            # Active catalog matches the current package; historical inputs live in the project.
            previous_standard = defaults_a['standard_ref']
            assert previous_standard != standard
            active_standards = {s['id'] for s in active['sources'] if s['type'] == 'standard'}
            catalog_root = ROOT / 'plugins/software-development/catalog'
            manifest_standards = {
                f"{item['identity']}:{item['revision']}"
                for name in json.loads((catalog_root / 'manifest.json').read_text())['types']['standard']
                for item in [json.loads((catalog_root / name).read_text())]
            }
            assert standard in active_standards, active_standards
            assert active_standards == manifest_standards, (active_standards, manifest_standards)
            empty_project = rpc('project.create', {'command_id':'http-unconfigured-project','payload':{'title':'尚未设置执行规范'}})['id']
            empty_draft = rpc('domain.entity.put', {'epoch':epoch,'project_id':empty_project,'entity_id':str(uuid.uuid4()),
                'type_ref':feature_type,'command_id':'http-unconfigured-draft','expected_revision':0,'data':{'title':'以包默认配置启动'}})
            # A missing regression recipe does not block a manual start. Verify
            # the effective defaults both on the project and on the frozen run.
            implicit = rpc('domain.workflow.start',
                {'epoch':epoch,'project_id':empty_project,'entity_id':empty_draft['id'],
                 'expected_revision':empty_draft['revision'],'command_id':'http-unconfigured-start','mode':'manual'})
            assert implicit['execution_id']
            frozen = rpc('query.work_configuration', {'project_id':empty_project,
                'owner_id':empty_draft['id'],'view':'selection'})['configuration']
            assert frozen['data']['workflow_ref'] == reference
            adopted = rpc('query.project_configuration', {'project_id':empty_project,'view':'selection'})['configuration']
            assert adopted['data']['standard_ref'] == standard
            # The package retains the old manager for explicitly selected historical
            # workflows. Implicit adoption follows the active workflow's role ports.
            bindings = defaults['role_agent_bindings'].copy()
            assert bindings.pop('software-development.role-team-manager:2') == (
                'software-development.agent-gpt-6-2-sol-team-manager:33')
            manager = defaults['orchestrator_role_ref']
            assert manager == 'software-development.role-team-manager:3'
            assert manager in bindings
            assert adopted['data']['role_agent_bindings'] == bindings
            assert frozen['data']['role_agent_bindings'] == bindings
            assert adopted['data']['orchestration'] == defaults['orchestration']
            configure(empty_project)
            configured_draft = rpc('domain.entity.put', {'epoch':epoch,'project_id':empty_project,'entity_id':str(uuid.uuid4()),
                'type_ref':feature_type,'command_id':'http-configured-draft','expected_revision':0,'data':{'title':'设置回归配方后启动'}})
            default_start = rpc('domain.workflow.start',
                {'epoch':epoch,'project_id':empty_project,'entity_id':configured_draft['id'],
                 'expected_revision':configured_draft['revision'],'command_id':'http-configured-default-start','mode':'manual'})
            assert default_start['execution_id']
            project_config = rpc('query.project_configuration', {'project_id':pid, 'view':'selection'})['configuration']
            current = rpc('query.workspace', {'project_id':pid})['active_project']
            rpc('project.configuration.update', {'project_id':pid,'command_id':'http-upgraded-configuration','target':pid,
                'expected_revision':current['revision'],'payload':{
                    'standard_ref':standard,'orchestration':{'mode':'manual'},
                    'role_agent_bindings':active['defaults']['role_agent_bindings'],
                    'harness_permission_ref':active['defaults']['harness_permission_ref'],
                    'sandbox_permission_ref':active['defaults']['sandbox_permission_ref'],
                    'test_configuration':project_config['data']['test_configuration']}})
            configured_draft = draft('升级后的工程规范启动回归')
            chosen = rpc('query.work_configuration', {'project_id':pid,'owner_id':configured_draft['id'],'view':'start'})['configuration']
            assert chosen['data']['workflow_ref'] == reference, chosen
            start = {'epoch':epoch,'project_id':pid,'entity_id':configured_draft['id'],'expected_revision':configured_draft['revision'],
                     'command_id':'http-upgraded-start','inputs':{}}
            mismatched = json.load(req('/rpc', {'jsonrpc':'2.0','id':1,'method':'domain.workflow.start',
                'params':{**start, 'work_configuration_ref':project_config['id']}}))
            assert mismatched['error']['data']['code'] == 'revision_conflict', mismatched
            started = rpc('domain.workflow.start', start)
            assert rpc('domain.workflow.start', start) == started
            frozen = rpc('query.workflow_instance', {'project_id':pid,'id':started['execution_id']})['record']['data']
            assert frozen['workflow_ref'] == reference, frozen['workflow_ref']
            assert frozen['plan']['standard_ref'] == standard
            assert frozen['role_agent_bindings'] == active['defaults']['role_agent_bindings']
            # Ctrl+C must wake the same scheduler stop checks and terminate an idle SSE.
            stream = http.client.HTTPConnection(url.removeprefix('http://'), timeout=2)
            stream.request('GET', '/events?cursor=999999999', headers={'Cookie':'; '.join(f'{c.name}={c.value}' for c in cookies)})
            response = stream.getresponse()
            assert response.status == 200
            started = time.monotonic()
            child.send_signal(signal.SIGINT)
            signal_shutdown = wait_for_shutdown(child, response, started)
            stream.close()
            if os.name == 'posix':
                for signum in (signal.SIGTERM, signal.SIGHUP):
                    child.stdout.close()
                    child.stderr.close()
                    child = subprocess.Popen(host_args,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,cwd=directory,env=env)
                    child.stdout.readline()
                    url=child.stdout.readline().strip()
                    client.open(urllib.request.Request(url + "/session", session_body(url),
                        {"Content-Type": "application/json"}), timeout=10).close()
                    stream = http.client.HTTPConnection(url.removeprefix('http://'), timeout=2)
                    stream.request('GET', '/events?cursor=999999999', headers={'Cookie':'; '.join(f'{c.name}={c.value}' for c in cookies)})
                    response=stream.getresponse()
                    assert response.status == 200
                    started=time.monotonic()
                    child.send_signal(signum)
                    elapsed=wait_for_shutdown(child,response,started)
                    stream.close()
                    events=[json.loads(line) for line in child.stderr.read().splitlines() if line.startswith('{')]
                    lifecycle=[e for e in events if e.get('type')=='host_lifecycle']
                    assert [e['event'] for e in lifecycle]==['shutdown_requested','runtime_stopped'], lifecycle
                    assert lifecycle[0]['reason']==signum.name, lifecycle
                    print(f'PASS real Host {signum.name}, SSE EOF, runtime cleanup, exit 0: {elapsed:.3f}s')
            print(f'PASS HTTP: auth, Host/Origin, JS/CSS, capabilities, Unicode/space path, process lock, idempotence, Artifact access, SSE EOF and shutdown (HTTP {http_shutdown:.3f}s, SIGINT {signal_shutdown:.3f}s), restart persistence, explicit project routing without shared selection, global SQLite settings, scoped SSE cursors' + ('; standalone copied binary' if '--standalone' in sys.argv else ''))
        finally:
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=4)
            child.stdout.close()
            child.stderr.close()

def purge_diagnostics_contract():
    # Exercise the current package independently of the historical upgrade fixture.
    from domain_client import Client

    with tempfile.TemporaryDirectory(prefix='devdesk-purge-http-') as directory, tempfile.TemporaryFile(mode='w+t') as host_log:
        dataset = Path(directory) / 'data'
        env = dict(os.environ)
        env.pop('DEVDESK_ACCESS_TOKEN', None)
        child = subprocess.Popen([str(BINARY),'--data',str(dataset),'--port','0'],
            stdout=subprocess.PIPE,stderr=host_log,text=True,cwd=directory,env=env)
        try:
            child.stdout.readline()
            url = child.stdout.readline().strip()
            assert url.startswith('http://127.0.0.1:'), url
            client = Client(url)
            package = ROOT / 'target/web/software-development.zip'
            installed = client.call('domain.install', archive=base64.b64encode(package.read_bytes()).decode())
            epoch = client.call('domain.activate', digest=installed['digest'], epoch=client.call('query.domain.active')['epoch'])['epoch']
            pid = client.call('domain.project.create', epoch=epoch, title='永久删除诊断', command_id='purge-project')['id']
            db_a = dataset / 'software-development/projects' / pid / 'project.sqlite3'
            defaults = client.call('query.domain.active')['defaults']
            project = client.call('query.workspace', project_id=pid, domain_epoch=epoch)['active_project']
            client.call('project.configuration.update', project_id=pid, domain_epoch=epoch, target=pid,
                command_id='purge-config', expected_revision=project['revision'], payload={
                    'workflow_ref':defaults['workflow_ref'],'role_agent_bindings':defaults['role_agent_bindings'],
                    'test_configuration':{'language':'JavaScript protocol fixture','independent_runner':'node_test',
                        'regression':{'runner':'node_test','files':['tests/fixture.test.mjs'],'image':'sha256:'+'a'*64,'timeout_seconds':30}},
                })
            doomed_id = str(uuid.uuid4())
            target = {'epoch':epoch,'project_id':pid,'entity_id':doomed_id}
            doomed = client.call('domain.entity.put', **target, type_ref='software-development.feature:1',
                command_id='purge-feature', expected_revision=0, data={'title':'待删除的 Feature','initial_requirement':'验证删除诊断'})
            doomed_workflow = client.call('domain.workflow.start', **target, expected_revision=doomed['revision'],
                workflow_ref=defaults['workflow_ref'], command_id='purge-workflow', mode='manual', inputs={})['execution_id']
            purge = {**target,'expected_revision':doomed['revision'],'command_id':'purge-feature-delete',
                     'type_ref':'software-development.feature:1','child_type_ref':'software-development.task:1','child_relation':'feature'}
            purge_diagnostics = {}
            def assert_purge_blocked(kind, status, identity, *message_parts):
                with client.request('/rpc', {'jsonrpc':'2.0','id':1,'method':'domain.entity.purge','params':purge}) as response:
                    request_id = int(response.headers['x-devdesk-request-id'])
                    error = json.load(response)['error']
                assert error['data']['code'] == 'domain_entity_busy', error
                blocker = error['data']['blocker']
                for key, value in {'kind':kind,'status':status,'project_id':pid,'entity_id':doomed_id,**identity}.items():
                    assert blocker[key] == value, blocker
                assert all(part in error['message'] for part in message_parts), error
                purge_diagnostics[request_id] = (error['message'], blocker)

            # The HTTP error and Host diagnostic must identify each concrete blocker.
            session_id, execution_id, operation_id = (str(uuid.uuid4()) for _ in range(3))
            with sqlite3.connect(db_a) as project_db:
                agent_ref, = project_db.execute("SELECT reference FROM source_definitions WHERE type='agent' LIMIT 1").fetchone()
                project_db.execute('INSERT INTO sessions(id,owner_id,agent,harness,sandbox,origin) VALUES(?,?,?,?,?,?)',
                    (session_id,doomed_id,agent_ref,'fixture','fixture','human'))
                project_db.execute('INSERT INTO executions(id,session_id,operation_id,image_digest,status,writer_revoked) VALUES(?,?,?,?,?,0)',
                    (execution_id,session_id,operation_id,'fixture','running'))
            assert_purge_blocked('execution','running',{'execution_id':execution_id,'session_id':session_id,
                'operation_id':operation_id,'writer_revoked':False},execution_id,'写入权限尚未撤销')

            with sqlite3.connect(db_a) as project_db:
                project_db.execute("UPDATE executions SET writer_revoked=1,status='released' WHERE id=?", (execution_id,))
                step_id, step_data = project_db.execute("""SELECT execution_id,data FROM workflow_display_steps
                    WHERE instance_id=? AND json_extract(data,'$.step')='requirements'""", (doomed_workflow,)).fetchone()
                project_db.execute("""UPDATE workflow_display_steps SET data=json_set(data,'$.status','running')
                    WHERE instance_id=? AND execution_id=?""", (doomed_workflow,step_id))
            frozen_plan = client.call('query.workflow_instance', project_id=pid, domain_epoch=epoch, id=doomed_workflow)['record']['data']['plan']
            step_name = next(step['name'] for step in frozen_plan['document']['steps'] if step['key']=='requirements')
            assert_purge_blocked('workflow_step','running',{'workflow_instance_id':doomed_workflow,'execution_id':step_id,
                'step':'requirements','step_name':step_name},step_name,step_id)

            platform_id = str(uuid.uuid4())
            with sqlite3.connect(db_a) as project_db:
                project_db.execute('UPDATE workflow_display_steps SET data=? WHERE instance_id=? AND execution_id=?',
                    (step_data,doomed_workflow,step_id))
                project_db.execute("""INSERT INTO governance_records
                    (id,type,definition_id,scope,name,version,content_hash,refs,data,immutable,revision,created_at)
                    VALUES(?,'platform_publish_stage',?,?,?,1,?,'{}',?,0,1,1)""",
                    (platform_id,doomed_workflow,json.dumps('project:'+pid),'发布候选提交','a'*64,
                     json.dumps({'root_instance_id':doomed_workflow,'status':'prepared'})))
            assert_purge_blocked('platform_operation','prepared',{'operation_id':platform_id,
                'record_type':'platform_publish_stage','root_instance_id':doomed_workflow},'发布候选提交',platform_id)

            repository_id = str(uuid.uuid4())
            with sqlite3.connect(db_a) as project_db:
                project_db.execute("UPDATE governance_records SET data=json_set(data,'$.status','completed') WHERE id=?", (platform_id,))
                project_db.execute("INSERT INTO extension_operations(id,project_id,extension_id,owner_id,kind,action,status,runnable,blocking,reason,revision) VALUES(?,?,'engineering.git',?,'create_worktree',?,'needs_reconciliation',0,1,'fixture',1)",
                    (repository_id,pid,doomed_id,json.dumps({'kind':'create_worktree','owner':doomed_id,'worktree_kind':'primary','base':'a'*40})))
            assert_purge_blocked('extension_operation','needs_reconciliation',{'operation_id':repository_id,
                'operation_name':'create_worktree'},'create_worktree',repository_id)
            with sqlite3.connect(db_a) as project_db:
                project_db.execute("UPDATE extension_operations SET status='completed',receipt='{}',blocking=0,revision=revision+1 WHERE id=?", (repository_id,))

            assert client.call('domain.entity.purge', **purge) == {'id':doomed_id,'deleted':True}
            with client.request('/shutdown', lifecycle_command(client.request)) as response:
                assert json.load(response)['ok']
            exit_code = child.wait(timeout=5)
            host_log.seek(0)
            assert exit_code == 0, f'Host exited with {exit_code}:\n{host_log.read()}'
            actual_diagnostics = {}
            for line in host_log:
                if line.startswith('{'):
                    record = json.loads(line)
                    if record.get('type') == 'rpc_diagnostic' and record.get('error_code') == 'domain_entity_busy':
                        assert record['method'] == 'domain.entity.purge', record
                        actual_diagnostics[record['request_id']] = (record['error_message'],record['blocker'])
            assert actual_diagnostics == purge_diagnostics, actual_diagnostics
            print('PASS permanent deletion: execution writer, running step, platform and repository blockers match Host diagnostics')
        finally:
            if child.poll() is None:
                child.terminate()
                child.wait(timeout=4)
            child.stdout.close()


def connection_contract():
    with tempfile.TemporaryDirectory(prefix='devdesk-connection-http-') as directory:
        token = 'synthetic-http-connection-key-not-a-real-secret'
        env = {**os.environ, 'DEVDESK_ACCESS_TOKEN':token}
        clean_env = dict(env)
        del clean_env['DEVDESK_ACCESS_TOKEN']
        rejected_data = Path(directory) / 'must-not-be-created'
        denied = subprocess.run([str(BINARY),'--host','192.0.2.10','--data',str(rejected_data)], env=clean_env, capture_output=True, text=True, timeout=10)
        assert denied.returncode != 0 and 'DEVDESK_ACCESS_TOKEN' in denied.stderr
        assert not rejected_data.exists()
        child = subprocess.Popen([str(BINARY),'--host','127.0.0.1','--data',str(Path(directory)/'data'),'--port','0','--web-dir',str(ROOT/'web/dist/core')], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        peer = None
        try:
            child.stdout.readline()
            url = child.stdout.readline().strip()
            assert url.startswith('http://127.0.0.1:'), child.stderr.read() if child.poll() is not None else url
            cookies = http.cookiejar.CookieJar()
            client = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(cookies))
            def req(path, data=None, headers=None):
                request=urllib.request.Request(url+path, json.dumps(data).encode() if data is not None else None, {'Content-Type':'application/json',**(headers or {})})
                try:return client.open(request,timeout=10)
                except urllib.error.HTTPError as error:return error
            probe=req('/connection', headers={'Origin':'http://another-kernel.invalid'})
            assert probe.status==200 and probe.headers['Access-Control-Allow-Origin']=='*'
            assert probe.headers.get('Set-Cookie') is None
            assert json.load(probe)=={'product':'devdesk','protocol_version':1,'authentication_required':True,'drain':os.name=='posix'}
            assert req('/connection',headers={'Host':'evil.invalid'}).status==403
            assert req('/').status==200 and len(cookies)==0
            for endpoint in ['/capabilities','/events','/artifacts/unknown']:
                assert req(endpoint).status==401
            assert req('/rpc',{}).status==401
            assert req('/session',{'access_token':token},{'Origin':'http://evil.invalid'}).status==403
            assert req('/session',{'access_token':'wrong'}).status==401 and len(cookies)==0
            session=req('/session',{'access_token':token},{'Origin':url})
            assert session.status==200
            assert 'HttpOnly' in session.headers['Set-Cookie'] and 'SameSite=Strict' in session.headers['Set-Cookie']
            assert token not in session.headers['Set-Cookie']
            assert json.load(session)=={'ok':True}
            assert json.load(req('/capabilities'))['setup_required'] is False
            # Browsers share cookies across ports. Distinct names must keep
            # both protected kernels signed in without overwriting a session.
            peer = subprocess.Popen([str(BINARY),'--data',str(Path(directory)/'peer'),'--port','0'], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            peer.stdout.readline()
            peer_url = peer.stdout.readline().strip()
            original_url = url
            url = peer_url
            assert req('/capabilities').status==401
            assert req('/session',{'access_token':token}).status==200
            assert len(cookies)==2
            assert json.loads(req('/capabilities').read())['setup_required'] is False
            assert json.load(req('/shutdown',lifecycle_command(req)))['ok']
            assert peer.wait(timeout=5)==0
            url = original_url
            assert req('/capabilities').status==200
            rpc=req('/rpc',{'jsonrpc':'2.0','id':1,'method':'query.workspace','params':{}})
            assert rpc.headers.get('Access-Control-Allow-Origin') is None
            assert json.load(rpc)['result']['projects']==[]
            assert req('/rpc',{}, {'Origin':'http://evil.invalid'}).status==403
            assert req('/connection').headers.get('Set-Cookie') is None
            assert json.load(req('/shutdown',lifecycle_command(req)))['ok']
            assert child.wait(timeout=5)==0
            print('PASS connection: discovery-only CORS, no anonymous remote session, key authentication, Host/Origin protection, HttpOnly cookies with separate port names, remote opt-in before dataset initialization')
        finally:
            if peer is not None:
                if peer.poll() is None:peer.terminate();peer.wait(timeout=5)
                peer.stdout.close();peer.stderr.close()
            if child.poll() is None:
                child.terminate();child.wait(timeout=5)
            child.stdout.close();child.stderr.close()

if __name__=='__main__':
    purge_diagnostics_contract()
    if '--purge-diagnostics-only' not in sys.argv:
        run()
        connection_contract()
