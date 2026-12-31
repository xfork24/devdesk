"""Read-only acceptance of a completed delivery, including actual project tests.

Unlike a green workflow counter, this checks the original contract, exact Human
decisions, independent Red/Green, all source/merge regressions and Git receipts.
Requires the observed Host's local data directory for durable corroboration.
"""
import argparse
import hashlib
import json
import re
import sqlite3
import subprocess
from contextlib import ExitStack, closing
from pathlib import Path, PurePosixPath

from client import Client
from engineering_evidence import (
    check_publication,
    check_scope,
    check_tree,
    frozen_document,
    require,
    value_digest,
    verify_git_file,
    verify_source_contract,
)
from export_evidence import (
    evidence_roots,
    feature_database,
    read_payload,
    record_reader,
)
from workflow_observer import read_workflow_tree

HUMAN_GATES = {'requirements_review', 'design_review', 'plan_review', 'approval'}


def nonempty(value):
    return isinstance(value, str) and bool(value.strip())


def project_selection(db, context):
    """Resolve only the pinned project revision and its dependencies in this snapshot."""
    project = context['project']
    scope = 'project:' + project

    def source(kind, ref):
        row = db.execute("SELECT identity,json_extract(scope,'$'),refs,data FROM source_definitions "
                         "WHERE reference=? AND type=?", (ref, kind)).fetchone()
        require(row and row[1] in ('global', scope), f'Missing or foreign frozen {kind}')
        if kind == 'project_configuration':
            require(row[0] == project and row[1] == scope, 'Wrong project configuration owner')
        return row

    saved = json.loads(source('project_configuration', context.get('configuration_id'))[3])
    fields = ('role_agent_bindings', 'workflow_ref', 'standard_ref', 'test_configuration')
    require(all(saved[k] == context[k] for k in fields) and saved['orchestration']['mode'] == context['mode'],
            'Context differs from saved project configuration')
    for role, agent in saved['role_agent_bindings'].items():
        source('role', role)
        source('agent', agent)
    source('sandbox', saved['sandbox_ref'])
    for target in ('harness', 'sandbox'):
        permission = source('permission_profile', saved[target + '_permission_ref'])
        require(json.loads(permission[3])['target_kind'] == target, 'Wrong permission target')
    roots = json.loads(source('standard', saved['standard_ref'])[2])['root_workflow_refs']
    require(isinstance(roots, list), 'Invalid frozen Standard roots')
    return saved, roots


def check_work_configuration(db, stored, context, selection, frozen, parent=None):
    """The launch plan pins an entity revision, which in turn pins its source."""
    saved, roots = selection
    project, owner = context['project'], frozen['owner_id']
    ref, plan = frozen['work_configuration_ref'], frozen['plan']
    row = db.execute(
        "SELECT version,refs,content_hash FROM governance_records WHERE type='work_configuration' "
        "AND id=? AND immutable=1 AND definition_id=? AND owner_project=? AND json_extract(scope,'$')=?",
        (ref, owner, project, 'project:' + project)).fetchone()
    automatic = parent is None and context.get('mode') == 'agent-auto'
    suffix = f".execution.{frozen['instance_id']}" if automatic else ''
    require(row and row[0] > 0 and ref == f'work-configuration.{owner}{suffix}:{row[0]}',
            'Missing immutable work configuration for this project and owner')
    work = stored('work_configuration', ref)
    require(value_digest([json.loads(row[1]), work]) == row[2], 'Work configuration digest mismatch')
    if automatic:
        run = frozen['instance_id']
        admission = stored('workflow_plan_admission', 'workflow-plan-admission:' + run)
        request = admission['request']
        require(run == context['root'] == request['instance_id'] and work.get('execution_only') is True
                and admission['configuration_ref'] == ref and request['workflow_ref'] == plan['workflow_revision_id']
                and request['role_agent_bindings'] == frozen['role_agent_bindings'] and plan['document_override'] is True
                and all(key == role['role_ref'] and request['role_agent_bindings'][key] in plan['definitions']
                        for key, role in plan['roles'].items()) and plan['roles'],
                'Wrong admitted automatic execution selection')
        # Inline plans put project ownership in the guarded work record, and
        # bind agents in the immutable request instead of the source codec.
        plan = dict(plan, project_id=work['work']['project'], workflow_ref=plan['workflow_revision_id'],
                    sandbox_ref=plan['execution_selection']['sandbox_ref'], role_agent_bindings=request['role_agent_bindings'])
    require(plan['project_id'] == project and work['work'] == {'kind': 'entity', 'project': project, 'id': owner},
            'Wrong work configuration owner')
    if parent is None:
        source = context['configuration_id']
        require(owner == context['feature'] and work['workflow_ref'] == saved['workflow_ref'],
                'Wrong Feature owner or workflow')
    else:
        source, invocation, inputs = parent
        item = inputs['item']
        require(owner != context['feature'] and item['id'] == owner and item['work_ref'] == work['work'] and
                item['relations']['feature'] == [context['feature']] and
                invocation['owner_id'] == invocation['member_identity'] == owner and
                invocation['input_digest'] == value_digest(inputs) and
                all(invocation[k] == frozen[k] for k in ('workflow_ref', 'work_configuration_ref', 'standard_ref')),
                'Wrong Task owner, invocation or Feature membership')
    require(work['source_configuration_ref'] == source, 'Wrong saved configuration ancestry')
    base = work['base_workflow_ref']
    rewrites = (saved.get('standard_provenance') or {}).get('source_rewrites', {})
    require(base in roots and rewrites.get(base, base) == work['workflow_ref'] and
            plan['work_configuration_ref'] == ref and
            all(work[k] == frozen[k] == plan[k] for k in ('standard_ref', 'workflow_ref')) and
            all(plan[k] == work[k] for k in ('base_workflow_ref', 'harness_permission_ref', 'sandbox_ref')),
            'Wrong frozen workflow or Standard')
    inherited = ('standard_ref', 'role_agent_bindings', 'test_configuration', 'orchestration',
                 'harness_permission_ref', 'sandbox_ref', 'sandbox_permission_ref')
    execution = plan['execution_selection']
    require(all(work[k] == saved[k] for k in inherited) and execution['sandbox_ref'] == work['sandbox_ref'] and
            all(execution[target]['mode'] == 'profile' and
                execution[target].get('permission_revision_id') == saved[target + '_permission_ref']
                for target in ('harness', 'sandbox')), 'Wrong inherited project selection')
    roles = work['role_agent_bindings']
    require(roles == frozen['role_agent_bindings'] and plan['role_agent_bindings'] and
            all(roles.get(role) == agent for role, agent in plan['role_agent_bindings'].items()),
            'Wrong saved role selection')


def check_confirmation(decision, step):
    require(decision.get('actor', {}).get('kind') == 'human', 'Missing actual Human decision')
    require(decision.get('execution_id') == step['id'] and
            decision.get('input_digest') == step['input_digest'] and
            decision.get('outputs') == step['outputs'], 'Stale Human decision')
    require(not any(decision.get(k) for k in
                    ('override_completion', 'manual_approval', 'exception_scope')),
            'Completion exception cannot substitute for evidence')


def check_principal(operator, project, role):
    require(isinstance(operator, dict) and nonempty(operator.get('subject_id')), 'Missing operator identity')
    grant = operator.get('grant')
    if grant is None:
        require(operator.get('source') in ('configured_token', 'local_bootstrap'), 'Unknown personal login')
        return False
    require(operator.get('source') == 'local_principal' and isinstance(grant, dict)
            and grant.get('project_id') == project and grant.get('role') == role
            and type(grant.get('version')) is int and grant['version'] > 0, 'Invalid named project grant')
    return True


def check_signature(db, instance, runtime, step, *, requested):
    (raw,), = db.execute("SELECT data FROM governance_records WHERE type='workflow_confirmation' AND definition_id=?",
                         (step['id'],)).fetchall()
    confirmation = json.loads(raw)
    check_confirmation(confirmation, step)
    operator = confirmation.get('operator') or {}
    named = check_principal(operator, runtime['project_id'], 'approver')
    request_id = confirmation.get('request_id')
    if requested or named or request_id:
        require(request_id and nonempty(confirmation.get('reason')), 'Missing signed request or reason')
        (identity, raw), = db.execute("SELECT id,data FROM governance_records WHERE type='workflow_human_decision' AND definition_id=?",
                                      (request_id,)).fetchall()
        decision = json.loads(raw)
        revision, parent, raw = db.execute("SELECT revision,definition_id,data FROM governance_records WHERE type='workflow_pending_decision' AND id=?",
                                           (request_id,)).fetchone()
        original = json.loads(raw)
        binding, request = decision['binding'], decision['request']
        require(parent == instance and original['status'] == 'approved' and
                original['decision_ref'] == identity and value_digest(original['request']) == value_digest(request) and
                decision['approved'] is True and decision['actor']['kind'] == 'human' and
                value_digest(decision['operator']) == value_digest(operator) and decision['reason'] == confirmation['reason'] and
                request['operation'] in ('workflow.step.confirm', 'workflow.step.accept'),
                'Request did not authorize this confirmation')
        args = request['arguments']
        require(args['instance_id'] == instance and args['execution_id'] == step['id'] and
                args['outputs'] == step['outputs'] and args['input_digest'] == step['input_digest'] and
                decision['plan_revision_id'] == args['plan_revision_id'] == original['plan_revision_id'] and
                binding['project_id'] == runtime['project_id'] and binding['request_id'] == request_id and
                type(binding['request_revision']) is int and 0 < binding['request_revision'] == revision - 1
                and binding['request_digest'] == value_digest(request),
                'Stale or unrelated human signature')
        requester = original.get('operator')
        require(value_digest(binding['requester']) == value_digest(requester), 'Wrong requester')
        if requester is None:
            require(original.get('actor', {}).get('kind') in ('controller', 'driver', 'segment'),
                    'Missing request origin')
        else:
            if check_principal(requester, runtime['project_id'], 'operator'):
                require(named, 'Named request needs a project approver')
        same = (requester or {}).get('subject_id') == operator['subject_id']
        require(binding['independent_required'] is named and binding['same_subject'] is same
                and not (named and same), 'Wrong project approver')
    return confirmation


def check_risks(confirmation, packet, publication, source, candidate, opinion, review):
    require(packet.get('publication') == publication and packet.get('source_regression') == source and
            packet.get('merge_regression') == candidate and packet.get('product_acceptance') == opinion and
            packet.get('review') == review, 'Approval does not cover the current candidate and evidence')
    risks = opinion.get('open_issues')
    require(isinstance(risks, list) and (opinion.get('recommendation') == 'ready' or
            (opinion.get('recommendation') == 'needs_attention' and risks)), 'Blocking product opinion')
    signed = confirmation.get('acknowledgements') or []
    require(isinstance(signed, list) and len(signed) == len(risks) and
            (not risks or nonempty(confirmation.get('reason'))), 'Missing per-risk acceptance')
    for risk, item in zip(risks, signed):
        require(nonempty(risk) and item.get('issue') == risk and item.get('candidate') == publication['revision']
                and item.get('decision') == 'accept_risk' and nonempty(item.get('reason')),
                'Risk decision is stale or incomplete')


def check_test(result, candidate, red=False):
    require(result.get('status') == 'succeeded' and not result.get('skipped') and not result.get('waived') and not result.get('failure_type'),
            'Test was skipped or unsuccessful')
    require(result.get('candidate') == candidate, 'Test candidate mismatch')
    require(result.get('container_id') and result.get('writer_revoked') is True and
            result.get('image_digest', '').startswith('sha256:'), 'Missing isolated execution proof')
    execution = result.get('execution')
    require(isinstance(execution, dict) and execution.get('command') and
            execution.get('files') and execution.get('cwd') == '/work', 'Missing test execution')
    counts = result.get('counts', {})
    require(counts.get('tests', 0) > 0, 'Zero tests cannot prove regression')
    require(all(type(counts.get(k)) is int and counts[k] >= 0 for k in ('failed', 'passed', 'tests')) and
            counts['failed'] + counts['passed'] == counts['tests'] and
            all(counts.get(k, 0) == 0 for k in ('skipped', 'cancelled', 'todo')) and
            type(result.get('exit_code')) is int and execution.get('exit_code') == result['exit_code'],
            'Incomplete counts or inconsistent exit code')
    if red:
        require(result.get('expected_failure') is True and result.get('assertion_failed') is True and
                counts.get('failed', 0) > 0 and result.get('exit_code') not in (0, None),
                'Red must fail a business assertion')
    else:
        require(result.get('expected_failure') is False and result.get('exit_code') == 0 and
                not result.get('assertion_failed') and counts['failed'] == 0, 'Tests did not all pass')
    require(result.get('report') and hashlib.sha256(result['report'].encode()).hexdigest() ==
            result.get('report_sha256'), 'Test report digest mismatch')


def check_frozen_test(repository, result, revision, *, red=False, recipe=None):
    check_test(result, revision, red)
    execution = result['execution']
    actual = result['recipe']
    require(result['origin'] == 'external' and result['operation_id'] and
            re.fullmatch(r'sha256:[0-9a-f]{64}', result['image_digest']) and
            actual['image'] == result['image_digest'] and execution['recipe_digest'] == value_digest(actual)
            and not result.get('execution_file_gaps') and execution['stdout'] == result['report']
            and execution['termination'] == {'writer_revoked': True, 'cancelled': False, 'timed_out': False},
            'Missing actual frozen test execution')
    if recipe is not None:
        expected = {k: v for k, v in recipe.items() if v is not None and v != []}
        expected['image'] = recipe.get('image') or result['image_digest']
        def invocation(command):
            return {'cwd': '.', 'environment': {}, **command}
        if 'command' in expected:
            expected['command'] = invocation(expected['command'])
        if 'preparation' in expected:
            expected['preparation'] = list(map(invocation, expected['preparation']))
        require(actual == expected, 'Different project test recipe')
    files = execution['files']
    require(sorted(f['path'] for f in files) == sorted(actual['files']) and
            re.fullmatch('[a-f0-9]{40}|[a-f0-9]{64}', revision), 'Incomplete test sources or invalid SHA')
    for item in files:
        path = PurePosixPath(item['path'])
        require(not path.is_absolute() and '..' not in path.parts, 'Invalid test path')
        blob = subprocess.check_output(['git', '-C', str(repository), 'show', '--no-textconv',
                                        revision + ':' + str(path)], timeout=15)
        verify_git_file(result, item, blob, repository.parent.name)


def check_merge(merged, publication):
    revision = publication['revision']
    require(merged.get('publication') == publication, 'Merge used a different publication')
    require(merged.get('pull_request', {}).get('merged') is True and
            merged['pull_request'].get('merge_commit') == revision and
            merged.get('revision') == revision, 'PR did not merge the tested candidate')
    if 'pull_request' in publication:
        require(all(merged['pull_request'][key] == publication['pull_request'][key]
                    for key in ('repository', 'number', 'head_branch', 'base_branch', 'head', 'marker')) and
                merged['sync']['previous'] == publication['target_revision'], 'Wrong PR or prior target')
    require(merged.get('synchronized') is True and
            merged.get('sync', {}).get('synchronized') is True and
            merged['sync'].get('revision') == revision, 'Missing exact target synchronization')


def check_unassisted(records, root, members, controller):
    """Normal Human confirmations are expected; maintenance controls are not."""
    require(controller['epoch'] == 1, 'Manager required a manual takeover/restart')
    for kind, definition, item in records:
        if kind == 'controller_input' and definition == controller['id']:
            raise AssertionError('Manager required supplemental operator input')
        if kind == 'workflow_change' and definition in members:
            raise AssertionError('Workflow required a runtime plan repair')
        if kind == 'workflow_human_decision' and item.get('request', {}).get('arguments', item['request']).get('instance_id') in members:
            require(item['request']['operation'] in ('workflow.step.confirm', 'workflow.step.accept'),
                    'Human approved or rejected an extra maintenance request')
        if (kind == 'workflow_decision' and item.get('root_instance_id') == root
                and item.get('actor', {}).get('kind') == 'human'):
            require(item['operation'] == 'confirm', 'Manual maintenance control: ' + item['operation'])


def read_output(client, instance, identity):
    offset, chunks, digest, metadata = 0, [], None, None
    for _ in range(256):
        row = client.rpc('workflow.outputs.read', {
            'id': instance, 'ids': [identity], 'offset': offset, 'max_bytes': 65536})['outputs'][0]
        require(row['id'] == identity, 'Output identity changed')
        data = row['data']
        if 'value' in data:
            require(offset == 0, 'Output representation changed during read')
            return data
        if digest is None:
            digest, metadata = data['provenance']['value_digest'], data
        require(data['provenance']['value_digest'] == digest and row['offset'] == offset,
                'Output cursor/digest changed')
        chunk = row['value_chunk']
        chunks.append(chunk)
        offset += len(chunk.encode())
        require(offset <= 16 * 1024 * 1024, 'Output exceeds acceptance reader budget')
        if row.get('next_offset') is None:
            body = ''.join(chunks)
            require(offset == row['total_bytes'] and hashlib.sha256(body.encode()).hexdigest() == digest,
                    'Incomplete output')
            return {**metadata, 'value': json.loads(body)}
        require(chunk and row['next_offset'] == offset, 'Output cursor did not advance')
    raise AssertionError('Output exceeds acceptance chunk budget')


def verify(client, root, data_root, unassisted=False, *, context=None, saved=None, require_pack=False):
    if not __debug__:
        raise RuntimeError("Evidence verification requires enabled assertions")
    if saved:
        tree = json.loads((saved / 'latest-tree.json').read_text())
        manager = json.loads((saved / 'latest-manager.json').read_text())
    else:
        tree = read_workflow_tree(client, root)
        manager = client.rpc('query.orchestration', {'root_instance_id': root})
    project = tree[root]['runtime']['project_id']
    feature = tree[root]['runtime']['owner_id']
    check_tree(tree, root, project)
    if context:
        check_scope(context, context['github_repo'])
        require((context['project'], context['feature'], context['root']) == (project, feature, root),
                'Wrong project, Feature or root')
    _, directory = evidence_roots(Path(data_root), project)
    repository = directory / 'repository'
    database = directory / 'project.sqlite3'
    report = {'root': root, 'project': project, 'instances': [], 'passed': False}
    agent_mode = not context or context.get('mode', 'agent-workflow') in ('agent-workflow', 'agent-auto')
    sessions, deliveries, numbers = set(), {}, set()
    with ExitStack() as stack:
        hot = stack.enter_context(closing(sqlite3.connect(database.as_uri() + '?mode=ro', uri=True)))
        hot.execute('BEGIN')
        db = stack.enter_context(feature_database(hot, directory, feature, require_pack=require_pack))
        report['sealed'] = db is not hot
        def payload(value):
            return read_payload(hot, db, directory, value)

        stored = record_reader(db, directory, feature)

        if context:
            implementation = next(step for step in tree[root]['runtime']['steps'] if step['step'] == 'implementation')
            invocations = {}
            for row, in db.execute("SELECT id FROM governance_records WHERE type='workflow_invocation' "
                                   "AND definition_id=? AND owner_project=? AND immutable=1",
                                   (implementation['id'], project)):
                call = stored('workflow_invocation', row)
                child = call['child_instance_id']
                require(child not in invocations and call['parent_execution_id'] == implementation['id'] and
                        call['parent_plan_revision_id'] == implementation['plan_revision_id'], 'Invalid Task invocation')
                invocations[child] = call

        if unassisted:
            rows = [(kind, definition, json.loads(raw)) for kind, definition, raw in db.execute(
                'SELECT type,definition_id,data FROM governance_records WHERE type IN '
                "('workflow_controller','controller_input','workflow_change','workflow_decision','workflow_human_decision')")]
            controller = next(item for kind, _, item in rows if kind == 'workflow_controller' and
                              item.get('root_instance_id') == root)
            cid = db.execute("SELECT id FROM governance_records WHERE type='workflow_controller' AND json_extract(data,'$.root_instance_id')=?", (root,)).fetchone()[0]
            check_unassisted(rows, root, set(tree), {**controller, 'id': cid})
            report['unassisted'] = True
        def snapshot(item):
            keys = ('id', 'step', 'status', 'outputs', 'input_digest', 'plan_revision_id', 'session_id', 'turn_id')
            return sorted((s['id'], [s.get(k) for k in keys]) for s in item['steps'])

        # Establish the Feature's original selection before validating its Tasks.
        for identity, view in sorted(tree.items(), key=lambda pair: pair[0] != root):
            runtime = stored('workflow_instance', identity)
            observed = view['runtime']
            require(all(runtime[k] == observed[k] for k in ('project_id', 'owner_id', 'root_instance_id',
                    'parent_execution_id', 'workflow_ref', 'active_plan_revision_id', 'status')),
                    'Workflow instance changed after observation')
            require(snapshot(runtime) == snapshot(observed), 'Saved view differs from current steps')
            sessions.update(s['session_id'] for s in runtime['steps'] if s.get('session_id'))
            require(all(s['status'] == 'completed' for s in runtime['steps']), 'Workflow is incomplete')
            revision, seen = runtime['active_plan_revision_id'], set()
            plan = None
            while revision:
                require(revision not in seen, 'Plan ancestry cycle')
                initial_revision = revision
                seen.add(revision)
                frozen = stored('workflow_plan_revision', revision)
                require(frozen['instance_id'] == identity and frozen['owner_id'] == runtime['owner_id'],
                        'Plan belongs to another workflow or owner')
                source = frozen_document(db, frozen)
                if plan is None:
                    plan = frozen['plan'].get('document', source)
                    require(frozen['workflow_ref'] == runtime['workflow_ref'] and
                            payload(frozen['inputs']) == payload(runtime['inputs']) and
                            frozen['role_agent_bindings'] == runtime['role_agent_bindings'],
                            'Execution changed the frozen inputs or roles')
                revision = frozen.get('parent_revision_id')
            verify_source_contract(source, plan, unassisted)
            require(runtime['role_agent_bindings'] == frozen['role_agent_bindings'],
                    'Frozen role bindings changed')
            if context:
                inherited = None
                if identity == root:
                    require(implementation['plan_revision_id'] in seen, 'Wrong Feature parent plan')
                    selection = project_selection(db, context)
                    feature_ref = frozen['work_configuration_ref']
                else:
                    invocation = invocations.get(identity)
                    require(invocation and invocation['initial_plan_revision_id'] == initial_revision,
                            'Missing original Task invocation')
                    inherited = feature_ref, invocation, payload(frozen['inputs'])
                check_work_configuration(db, stored, context, selection, frozen, inherited)
            for kind in ('workflow_waiver', 'workflow_change'):
                for raw, in db.execute('SELECT data FROM governance_records WHERE type=?', (kind,)):
                    item = json.loads(raw)
                    if item.get('instance_id') == identity:
                        require(kind != 'workflow_waiver' and not item.get('bypassed'), 'Bypassed mandatory work')

            steps = {s['step']: s for s in runtime['steps']}
            require(set(steps) == {s['key'] for s in plan['steps']}, 'Incomplete frozen workflow')
            cache = {}
            def output(key, port='result', tool=None, *, steps=steps, cache=cache,
                       identity=identity, runtime=runtime):
                step = steps[key]
                oid = step['outputs'][port]
                if oid not in cache:
                    item = stored('workflow_output', oid)
                    item['value'] = payload(item['value'])
                    if client:
                        require(read_output(client, identity, oid)['value'] == item['value'],
                                'Host and archived output differ')
                    cache[oid] = item
                item = cache[oid]
                provenance = item['provenance']
                require(item['execution_id'] == step['id'] and item['port'] == port and
                        item['input_digest'] == step['input_digest'] and
                        provenance['value_digest'] == value_digest(item['value']), 'Stale output binding')
                if tool:
                    require(provenance['kind'] == 'platform' and provenance['tool'] == tool and
                            provenance['call_id'] == step['tool_call_id'], 'Missing platform provenance')
                    call = stored('platform_call', provenance['call_id'])
                    request = call['request']
                    require(call['status'] == 'succeeded' and call['handler'] == tool and
                            call['issuer'] == 'kernel_platform' and call['root_instance_id'] == root and
                            request['instance_id'] == identity and request['owner_id'] == runtime['owner_id'] and
                            request.get('caller') is None and
                            request['project_id'] == project and request['execution_id'] == step['id'] and
                            call['receipt_digest'] == provenance['value_digest'] and
                            payload(call['receipt']) == item['value'], 'Durable receipt mismatch')
                return item['value']

            signatures = {}
            for definition in plan['steps']:
                key = definition['key']
                if definition.get('confirmation') == 'human':
                    signatures[key] = check_signature(db, identity, runtime, steps[key], requested=agent_mode)
                if key.endswith('review'):
                    review = output(key)
                    require(review.get('approve') is True and review.get('checks') and
                            all(c.get('passed') is True for c in review['checks']),
                            'Independent review rejected or has failed checks')
                if definition['executor']['type'] == 'agent':
                    step = steps[key]
                    output(key)
                    proof = cache[step['outputs']['result']]['provenance']
                    turn = db.execute('SELECT consumed,status FROM turns WHERE id=? AND session_id=?',
                                      (step['turn_id'], step['session_id'])).fetchone()
                    require(proof['kind'] == 'agent' and proof['turn_id'] == step['turn_id'] and
                            turn == (1, 'completed'), 'Missing actual Agent turn')
            if identity == root:
                require(set(signatures) == HUMAN_GATES, 'Missing mandatory human checkpoint')
                children = output('implementation')
            policy = plan.get('delivery_policy')
            if policy is None:
                sources = plan['operation_evidence']['git.delivery']['sources']
                policy = {
                    'source_publication_step': sources['source_publication']['source']['step'],
                    'source_regression_step': sources['source_regression']['source']['step'],
                    'merge_regression_step': sources['candidate_regression']['source']['step'],
                    'independent_green_step': sources.get('green', {}).get('source', {}).get('step'),
                }
            configuration = payload(runtime['inputs'])['test_configuration']
            config = configuration['regression']
            require(config and config['runner'] in ('node_test', 'python_unittest', 'command') and
                    config.get('files') and not configuration.get('waiver'), 'Missing formal regression recipe')
            if context:
                require(configuration == context['test_configuration'], 'Test selection changed after launch')
            publication = output('publication', tool='git.delivery.open')
            published = output(policy['source_publication_step'], tool='git.source.publish')
            require(published['revision'] == publication['source_revision'], 'Published source changed')
            if context:
                check_publication(context, identity, runtime, publication, feature)
            regressions = []
            for key, candidate in ((policy['source_regression_step'], publication['source_revision']),
                                   (policy['merge_regression_step'], publication['revision'])):
                result = output(key, tool='tests.project')
                check_frozen_test(repository, result, candidate, recipe=config)
                regressions.append({'step': key, 'candidate': candidate, 'counts': result['counts'],
                                    'container': result['container_id'], 'operation': result['operation_id'],
                                    'image': result['image_digest'], 'limits': result.get('permissions', {}).get('limits')})
            source, candidate = (output(r['step']) for r in regressions)
            require(source['recipe'] == candidate['recipe'], 'Regression recipe or image changed')
            if 'approval' in signatures:
                check_risks(signatures['approval'], output('approval')['inputs'], publication, source, candidate,
                            output('product_acceptance'), output('review'))
            independent = None
            if policy.get('independent_green_step'):
                red = output('red', tool='tests.run')
                green = output(policy['independent_green_step'], tool='tests.run')
                check_frozen_test(repository, red, output('tests_snapshot')['revision'], red=True)
                check_frozen_test(repository, green, publication['source_revision'])
                require(red['recipe']['runner'] == configuration['independent_runner'] and
                        red['execution']['files'] == green['execution']['files'] and
                        red['recipe'] == green['recipe'] and red['counts']['tests'] == green['counts']['tests'],
                        'Independent tests changed between Red and Green')
                require(all(red[k] != green[k] for k in ('candidate', 'container_id', 'operation_id')),
                        'Red and Green did not use distinct actual executions')
                independent = {phase: {'candidate': result['candidate'], 'counts': result['counts'],
                                       'container': result['container_id']} for phase, result in (('red', red), ('green', green))}
            merged = output('merge', tool='git.delivery.merge')
            check_merge(merged, publication)
            number = merged['pull_request']['number']
            require(number not in numbers, 'PR reused across workflow instances')
            numbers.add(number)
            deliveries[identity] = merged
            listing = subprocess.run(['git', '-C', str(repository), 'ls-tree', '-rlz', publication['source_revision']],
                                     capture_output=True, check=True, timeout=15).stdout
            sizes = []
            for entry in listing.split(b'\0'):
                if not entry:
                    continue
                header, path = entry.split(b'\t', 1)
                parts = PurePosixPath(path.decode()).parts
                require(not set(parts) & {'node_modules', '.venv', '__pycache__', '.npm', '.cache'},
                        'Runtime dependencies entered the source snapshot: ' + path.decode())
                size = header.split()[-1]
                if size != b'-':
                    sizes.append(int(size))
            report['instances'].append({'id': identity, 'owner': runtime['owner_id'],
                'steps': len(steps), 'human_confirmations': len(signatures),
                'named_approvals': sum(s['operator'].get('grant') is not None for s in signatures.values()),
                'signers': {key: {k: decision[k] for k in ('operator', 'execution_id', 'request_id', 'outputs')}
                            for key, decision in signatures.items()}, 'regressions': regressions,
                'independent_tests': independent,
                'source_tree': {'files': len(sizes), 'bytes': sum(sizes), 'largest_blob_bytes': max(sizes, default=0)},
                'pull_request': merged['pull_request']['url'], 'revision': merged['revision']})
        require(sorted(map(value_digest, children)) ==
                sorted(value_digest(v) for k, v in deliveries.items() if k != root),
                'Feature did not consume all exact Task receipts')
        root_row = next(r for r in report['instances'] if r['id'] == root)
        mainline = directory / 'execution/worktrees/mainlines' / project
        if mainline.is_dir():
            checkout = ['git', '-C', str(mainline), 'rev-parse', 'HEAD']
        else:
            branch, = hot.execute("SELECT json_extract(data,'$.branch') FROM extension_resources WHERE extension_id='engineering.git' AND resource_type='workspace' AND owner_id=? AND slot_kind='mainline'", (project,)).fetchone()
            checkout = ['git', '-C', str(repository), 'rev-parse', '--verify', f'refs/heads/{branch}']
        head = subprocess.run(checkout, capture_output=True, text=True, check=True, timeout=15).stdout.strip()
        require(head == root_row['revision'], 'Mainline is not the accepted Feature revision')
        if context and context.get('initial_sha'):
            subprocess.run(['git', '-C', str(repository), 'merge-base', '--is-ancestor',
                            context['initial_sha'], deliveries[root]['publication']['target_revision']],
                           check=True, timeout=15)
        report['mainline'] = head
        regressions = [r for member in report['instances'] for r in member['regressions']]
        require(len({r['container'] for r in regressions}) == len(regressions) and
                len({r['operation'] for r in regressions}) == len(regressions),
                'Project regression reused an earlier execution receipt')
        if agent_mode:
            controller = stored('workflow_controller', manager['record']['id'])
            require(controller['status'] == manager['record']['data']['status'] == 'closed' and
                    controller['root_instance_id'] == root, 'Team manager is not closed')
            sessions.add(controller['session_id'])
            require(not any(d.get('current') is not False and d.get('data', {}).get('status') == 'pending'
                            for d in manager.get('decisions', [])), 'Unresolved current Human request')
        for session, status in db.execute('SELECT session_id,status FROM turns'):
            if session in sessions:
                require(status in ('completed', 'failed', 'cancelled'), 'Native turn is still active')
        stopped = set()
        for session, revoked in db.execute('SELECT session_id,writer_revoked FROM executions'):
            if session in sessions:
                require(revoked, 'Native worker cleanup has not completed')
                stopped.add(session)
        require(stopped == sessions, 'Missing native stop receipts')
        report['writer_cleanup_verified'] = True
    report['passed'] = True
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--url', required=True)
    parser.add_argument('--project', required=True)
    parser.add_argument('--root', required=True)
    parser.add_argument('--data', required=True, type=Path)
    parser.add_argument('--report', required=True, type=Path)
    parser.add_argument('--context', type=Path, help='Frozen probe context.json')
    parser.add_argument('--require-pack', action='store_true')
    parser.add_argument('--unassisted', action='store_true',
                        help='Reject maintenance inputs, plan repairs and Human controls beyond ordinary confirmations')
    args = parser.parse_args()
    domain = Client(args.url).rpc('query.domain.active')
    domain_epoch = domain['epoch'] if domain.get('active') else None
    result = verify(Client(args.url, args.project, domain_epoch=domain_epoch),
                    args.root, args.data, args.unassisted,
                    context=json.loads(args.context.read_text()) if args.context else None,
                    require_pack=args.require_pack)
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n')
    print(args.report)
