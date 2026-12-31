#!/usr/bin/env python3
"""Observe a Feature workflow from the released software development ZIP. Human decisions are never generated here."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import time
from client import Client
from delivery_target import delivery_target, install_probe_auth, require, stop_probe_host, usage_snapshot, verify_target
from workflow_observer import read_workflow_tree, observe_human_request, check_human_request, workflow_settled

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('--binary', type=Path, required=True)
parser.add_argument('--codex-auth-source', type=Path)
parser.add_argument('--github-repo', required=True)
parser.add_argument('--mainline', default='main')
parser.add_argument('--initial-sha', help='Exact initial SHA on the dedicated self-delivery branch')
parser.add_argument('--mode', choices=('manual', 'rust', 'agent-workflow', 'agent-auto'), help='Omit to inherit the saved project or release selection')
parser.add_argument('--manager-harness', choices=('codex', 'dsh'), default='codex',
                    help='Prepare the Harness selected for the root manager')
parser.add_argument('--web-dir', type=Path, help='Serve release Web Core for browser review')
parser.add_argument('--domain-zip', type=Path, required=True, help='Software development release ZIP')
parser.add_argument('--title', default='Normalize, format and compose with concurrent DAG')
parser.add_argument('--report-directory', type=Path, required=True)
parser.add_argument('--requirement-file', type=Path, required=True)
parser.add_argument('--resume', action='store_true')
parser.add_argument('--retry-setup', action='store_true',
                    help='Reuse the original project after setup failed before any workflow started')
parser.add_argument('--url', help='Observe an already running Host using report-directory/data; leave it running on exit')
parser.add_argument('--existing-project', help='Run in the specified existing project on --url')
parser.add_argument('--standard-ref', help='Exact Standard revision to use on a new run')
parser.add_argument('--bindings', type=Path, help='Exact Role-to-Agent bindings JSON for the selected Standard')
parser.add_argument('--test-configuration', type=Path, help='Explicit frozen project regression recipe JSON')
parser.add_argument('--timeout-seconds', type=int, default=1800, help='Bound observation of this same workflow instance')
parser.add_argument('--stop-at-human-decision', action='store_true',
                    help='Retain a concrete pending review packet and exit 3 for a later --resume')
parser.add_argument('--performance', action='store_true', help='Record native timing spans and observer query latency without changing workflow controls')
args = parser.parse_args()
if args.retry_setup and (args.resume or args.existing_project or args.url):
    parser.error('--retry-setup is only for the original private pre-start dataset')
if args.existing_project and not args.url:
    parser.error('--existing-project requires a running Host via --url')
connection = delivery_target(args.github_repo, args.mainline, args.initial_sha)
isolated = 'branch_namespace' in connection
if isolated and (args.url or args.existing_project or (not args.resume and not args.test_configuration)):
    parser.error('Self delivery requires its own Host, dataset and explicit regression recipe')
if not args.url and not args.codex_auth_source:
    parser.error('--codex-auth-source is required when the probe starts its own Host')
out = args.report_directory.resolve()
out.mkdir(parents=True, exist_ok=True)
require(args.resume == (out / 'context.json').exists(), 'Probe directory and resume mode disagree')
if args.retry_setup:
    require(not (out / 'start-receipt.json').exists(), 'A started workflow must resume from its original receipt')
verify_target(connection, args.initial_sha, out, args.resume)
domain_archive = args.domain_zip.read_bytes()
domain_digest = hashlib.sha256(domain_archive).hexdigest()
if args.resume:
    context = json.loads((out / 'context.json').read_text())
    args.mode = args.mode or context['mode']
    require(context['domain_digest'] == domain_digest and context['mode'] == args.mode,
            'Resume must retain the original domain digest and driver mode')
    if isolated:
        require(context['binary_sha256'] == hashlib.sha256(args.binary.read_bytes()).hexdigest(),
                'Resume must retain the original Host')
private = out / 'devdesk-host'
replacement = out / ('devdesk-host.' + str(time.time_ns()))
shutil.copy2(args.binary.resolve(), replacement)
replacement.replace(private)
identity = hashlib.sha256(private.read_bytes()).hexdigest()
(out / ('binary-' + identity + '.json')).write_text(json.dumps({'sha256': identity}))
archive = out / 'binaries' / identity / 'devdesk-host'
archive.parent.mkdir(parents=True, exist_ok=True)
if not archive.exists():
    shutil.copy2(private, archive)
attempt = out / 'attempts' / str(time.time_ns())
attempt.mkdir(parents=True)
for filename in ['probe_streamlined_workflow.py', 'delivery_target.py', 'client.py', 'workflow_observer.py']:
    shutil.copy2(Path(__file__).parent / filename, attempt / filename)
(attempt / 'identity.json').write_text(json.dumps({'binary_sha256': identity, 'resume': args.resume, 'performance': args.performance, 'time': time.time()}))
web = ['--web-dir', str(args.web_dir.resolve())] if args.web_dir else []
cleanup_auth = None
child = None
if not args.url:
    with (out / ('host-' + str(time.time_ns()) + '.log')).open('w') as log:
        child = subprocess.Popen([str(private), '--data', str(out / 'data'), '--port', '0', *web],
                                 stdout=log, stderr=subprocess.STDOUT,
                                 env={**os.environ, **({'DEVDESK_PERF_LOG': '1'} if args.performance else {})})
try:
    deadline = time.monotonic() + 180
    urls = [args.url] if args.url else []
    while not urls:
        logs = sorted(out.glob('host-*.log'))
        urls = [line for line in logs[-1].read_text().splitlines() if line.startswith('http://')]
        if urls:
            break
        assert child.poll() is None, 'Host stopped before listening'
        assert time.monotonic() < deadline, 'Host startup timeout'
        time.sleep(.1)
    client = Client(urls[0])
    if child is not None:
        cleanup_auth = install_probe_auth(out / 'data', args.codex_auth_source)
    if args.resume:
        client.project = context['project']
        client.domain_epoch = context.get('domain_epoch')
        context['url'] = urls[0]
        workspace = client.rpc('query.workspace')['active_project']['workspace_definition']
        require(all(workspace[k] == connection[k] for k in ('repository', 'mainline')), 'Resume target changed')
        context.setdefault('resumptions', []).append({'binary_sha256': identity, 'time': time.time()})
    else:
        status = client.rpc('query.domain.active')
        if args.existing_project:
            assert not status['active'] or status['active']['id'] == 'software-development'
        elif args.retry_setup:
            require((status['active'] or {}).get('digest') == domain_digest,
                    'Setup retry must retain the original active package')
        else:
            assert status['active'] is None, 'new dataset must start in the empty domain'
        if (status['active'] or {}).get('digest') != domain_digest:
            archive_params = {'archive': base64.b64encode(domain_archive).decode()}
            review = client.rpc('domain.review', archive_params)
            (out / 'domain-review.json').write_text(json.dumps(review, ensure_ascii=False, indent=2))
            installed = client.rpc('domain.install', {**archive_params, 'approved_review_digest': review['review_digest']})
            require(installed['digest'] == domain_digest, 'Installed archive differs from reviewed package')
            status = client.rpc('domain.activate', {'digest': domain_digest, 'epoch': status['epoch']})
        client.domain_epoch = status['epoch']
        defaults = status['defaults']
        project = args.existing_project or client.rpc('domain.project.create', {
            'epoch': status['epoch'], 'command_id': 'software-domain-live-project',
            'title': 'Software domain acceptance',
            'connection': connection,
        })['id']
        assert defaults['workflow_ref'].rsplit(':', 1)[0] == 'software-development.workflow-feature-development'
        assert defaults['task_workflow_ref'].rsplit(':', 1)[0] == 'software-development.workflow-task-development'
        assert defaults['standard_ref'].rsplit(':', 1)[0] == 'software-development.standard-engineering-delivery'
        client.open(project)
        if args.retry_setup:
            before_start = client.rpc('query.project_workflow_summary', {'view': 'operations'})
            require(not before_start['tasks'], 'Existing work must be reconciled before retrying setup')
        if args.existing_project:
            existing = client.rpc('query.workspace')['active_project']
            assert existing['id'] == args.existing_project
            assert existing['workspace_definition']['repository'] == args.github_repo
            assert existing['workspace_definition']['mainline'] == args.mainline
            # Use the normal GitHub reopen action to adopt the active domain's
            # sources into the existing project before selecting its Standard.
            reopened = client.rpc('domain.project.create', {
                'epoch': status['epoch'], 'command_id': 'adopt-domain-' + domain_digest[:16] + '-' + project,
                'title': existing['title'], 'connection': connection,
                'reuse_connection': True,
            })
            assert reopened['id'] == project, 'GitHub reopen did not reuse the requested project'
        client.wait(lambda: client.rpc('query.workspace'), lambda v: v['repository_ready'], 300)
        client.timeout = 1250
        runtime = client.rpc('runtime.prepare', {'provider': args.manager_harness})
        client.timeout = 180
        discovery = client.rpc('query.project_test_configuration')
        (out / 'test-discovery.json').write_text(json.dumps(discovery, ensure_ascii=False, indent=2))
        if isolated:
            require(discovery['revision'] == args.initial_sha, 'Project was checked out at an unexpected commit')
        current = client.rpc('query.workspace')['active_project']
        if not args.existing_project:
            client.command('project.update', project, current['revision'], {'concurrency': 4})
            current = client.rpc('query.workspace')['active_project']
        configuration_fields = ['workflow_ref', 'standard_ref', 'role_agent_bindings',
                                'harness_permission_ref', 'sandbox_ref', 'sandbox_permission_ref']
        configured = {key: defaults[key] for key in configuration_fields}
        if args.standard_ref:
            configured.pop('workflow_ref')
            configured['standard_ref'] = args.standard_ref
        if args.bindings:
            configured['role_agent_bindings'] = json.loads(args.bindings.read_text())
        elif isolated and args.manager_harness == 'codex':
            configured['role_agent_bindings'] = {**defaults['role_agent_bindings'],
                'software-development.role-architect:2': 'software-development.agent-gpt-6-2-sol-architect:12'}
        if args.test_configuration:
            configured['test_configuration'] = json.loads(args.test_configuration.read_text())
        previous = client.rpc('query.project_configuration', {'view': 'selection'}).get('configuration')
        expected_mode = args.mode or (previous['data'] if previous else defaults)['orchestration']['mode']
        if args.mode:
            configured['orchestration'] = {'mode': args.mode}
        elif not previous:
            require(expected_mode == 'agent-auto', 'New projects must default to Agent automatic planning')
        configuration = client.command('project.configuration.update', project, current['revision'], configured)
        args.mode = configuration['data']['orchestration']['mode']
        require(args.mode == expected_mode, 'Saved driver differs from explicit, project or release selection')
        (out / 'adoption-receipt.json').write_text(json.dumps(configuration, ensure_ascii=False, indent=2))
        test_configuration = configuration['data']['test_configuration']
        require(test_configuration and test_configuration.get('regression') and not test_configuration.get('waiver'),
                'Acceptance projects require actual regression tests')
        feature, root = client.start_domain_feature(
            title=args.title, requirement=args.requirement_file.read_text(),
            workflow_ref=configuration['data']['workflow_ref'], mode=args.mode,
            configuration_id=configuration['id'], target_branch=args.mainline, evidence=out,
        )
        context = {'url': urls[0], 'project': project, 'feature': feature, 'root': root, 'binary_sha256': identity,
                   'defaults': defaults, 'domain_epoch': client.domain_epoch, 'domain_digest': domain_digest, 'test_configuration': test_configuration, 'suite': 'streamlined', 'mainline': args.mainline, 'mode': args.mode, 'human_decisions_by_probe': 0}
        context['workflow_ref'] = configuration['data']['workflow_ref']
        context['standard_ref'] = configuration['data']['standard_ref']
        context['github_repo'] = args.github_repo
        context.update(branch_namespace=connection.get('branch_namespace'), initial_sha=args.initial_sha,
                       configuration_id=configuration['id'], role_agent_bindings=configuration['data']['role_agent_bindings'])
    (out / 'context.json').write_text(json.dumps(context, ensure_ascii=False, indent=2))
    def manual_actions(tree):
        # This client only drives the public manual scheduling actions. Human
        # confirmations, requests for input and exceptional repairs are separate.
        for identity, instance in reversed(list(tree.items())):
            if instance['runtime']['status'] in ('completed', 'cancelled'):
                continue
            view = client.rpc('query.workflow_control', {'id': identity, 'view': 'summary', 'limit': 64})
            command = None
            payload = {}
            if 'complete' in view['allowed_actions']:
                command = 'workflow.complete'
            else:
                for row in view['steps']:
                    step = row['execution']
                    if row['actions']['dispatch']['allowed']:
                        command = 'workflow.step.dispatch'
                    elif step['status'] == 'awaiting_acceptance' and row['actions']['accept']['allowed']:
                        command = 'workflow.step.accept'
                    if command:
                        payload = {'step': step['step'], 'execution_id': step['id']}
                        if command == 'workflow.step.accept':
                            payload.update(input_digest=step['input_digest'], outputs=step['outputs'])
                        break
            if command:
                try:
                    result = client.command(command, identity, view['record']['revision'], payload)
                except RuntimeError as failure:
                    if not any(code in str(failure) for code in (': revision_conflict:', ': resource_conflict:')):
                        raise
                    continue
                with (out / 'manual-actions.jsonl').open('a') as actions:
                    actions.write(json.dumps({'time':time.time(), 'method':command, 'instance':identity,
                                              'payload':payload, 'result':result}) + '\n')

    awaiting_plan = args.mode == 'agent-auto'
    driver_checked = False
    seen = set()
    deadline = time.monotonic() + args.timeout_seconds
    while True:
        assert time.monotonic() < deadline, 'Observation deadline exceeded; original workflow remains available for inspection/resume'
        if awaiting_plan:
            progress = client.rpc('query.orchestration', {'owner_id': context['feature'],
                                  'workspace_only': False, 'view': 'current'})
            (out / 'latest-planning.json').write_text(json.dumps(progress, ensure_ascii=False, indent=2))
            record = progress['record']
            control = record['data']
            require(control['owner_id'] == context['feature'] and control['project_id'] == context['project'],
                    'Unexpected automatic planning owner')
            require(control['status'] not in ('failed', 'needs_reconciliation', 'budget_exhausted'),
                    'Automatic planning stopped before admission: ' + str(control.get('reason') or control['status']))
            if not control.get('root_instance_id'):
                require(control.get('planning_instance_id') == context['root'] and control['status'] != 'closed',
                        'Reservation was cancelled or replaced')
                time.sleep(3)
                continue
            admission = progress['admission']
            require(control['root_instance_id'] == context['root'] and
                    admission['request_id'] == 'workflow-plan-request:' + context['root'] and
                    admission['actor']['controller_id'] == record['id'] and admission['plan_revision_id'],
                    'Admitted graph differs from reserved goal or leased controller')
            awaiting_plan = False
        query_started = time.perf_counter()
        tree = read_workflow_tree(client, context['root'])
        tree_finished = time.perf_counter()
        manager = client.rpc('query.orchestration', {'root_instance_id': context['root']})
        if not driver_checked:
            actual = client.rpc('query.workflow_driver', {'id': context['root']})
            driver = (actual['driver'] or {}).get('data', {})
            require(actual['root_instance_id'] == context['root'] and
                    driver.get('mode', 'manual') == args.mode, 'Effective root driver differs from saved mode')
            if args.mode in ('agent-workflow', 'agent-auto'):
                controller = manager['record']
                role = controller['data']['role_ref']
                require(driver['controller_id'] == controller['id'] and
                        controller['data']['agent_revision_id'] == context['role_agent_bindings'][role],
                        'Actual manager differs from the selected project binding')
            (attempt / 'root-driver.json').write_text(json.dumps(actual, ensure_ascii=False, indent=2))
            driver_checked = True
        if args.performance:
            with (out / 'observer-query-timings.jsonl').open('a') as measurements:
                measurements.write(json.dumps({'time': time.time(), 'instances': len(tree), 'tree_ms': (tree_finished-query_started)*1000, 'manager_ms': (time.perf_counter()-tree_finished)*1000}) + '\n')
        (out / 'latest-tree.json').write_text(json.dumps(tree, ensure_ascii=False, indent=2))
        (out / 'latest-manager.json').write_text(json.dumps(manager, ensure_ascii=False, indent=2))
        for request in manager.get('decisions', []):
            if request['data']['status'] == 'pending' and request['id'] not in seen:
                manager_url = urls[0] + '/?tab=execution&detail=manager&project_id=' + context['project'] + '&feature_id=' + context['feature']
                observation = observe_human_request(out, request, manager_url,
                    lambda saved: check_human_request(client, tree, saved))
                if not observation['diagnostic_passed']:
                    print('Human review diagnostic:', observation['diagnostic'], flush=True)
                print('Human review pending:', request['id'], observation['path'], flush=True)
                seen.add(request['id'])
                if args.stop_at_human_decision:
                    (out / 'blocked-human.json').write_text(json.dumps({
                        'request_id': request['id'], 'observation': observation,
                        'root': context['root'], 'human_decisions_by_probe': 0,
                    }, ensure_ascii=False, indent=2))
                    raise SystemExit(3)
        statuses = [(node['record']['id'], step['step'], step['status'], step['id'], step.get('round')) for node in tree.values()
                    for step in node['record']['data']['steps'] if step['status'] not in ['completed', 'queued', 'skipped']]
        status_digest = hashlib.sha256(json.dumps(statuses).encode()).hexdigest()
        if status_digest not in seen:
            with (out / 'timeline.jsonl').open('a') as history:
                history.write(json.dumps({'time': time.time(), 'statuses': statuses, 'instances': [{'id': key, 'status': value['runtime']['status'], 'owner_id': value['runtime']['owner_id']} for key, value in tree.items()]}, ensure_ascii=False) + '\n')
            print(json.dumps(statuses, ensure_ascii=False), flush=True)
            seen.add(status_digest)
        complete = (workflow_settled(tree, manager, context['root']) if args.mode in ('agent-workflow', 'agent-auto')
                    else all(view['runtime']['status'] == 'completed' for view in tree.values()))
        if complete:
            pages = usage_snapshot(client, context['root'])
            (attempt / 'usage.json').write_text(json.dumps(pages, ensure_ascii=False, indent=2))
            (out / 'completed.json').write_text(json.dumps({'time': time.time(), 'root': context['root'],
                'mode': args.mode, 'controller_status': 'closed' if args.mode in ('agent-workflow', 'agent-auto') else None,
                'human_decisions_by_probe': 0}))
            print('Real default workflow completed; evidence audit still required.', flush=True)
            break
        if args.mode == 'manual':
            manual_actions(tree)
        time.sleep(3)
finally:
    stop_probe_host(child, cleanup_auth)
    (attempt / 'observation-ended.json').write_text(json.dumps({'time_ms': round(time.time() * 1000)}))
    (out / 'observation-ended.json').write_text((attempt / 'observation-ended.json').read_text())
