"""Freeze and sample O13–O16 cases against project-scoped Host and business readbacks.

One explicit --launch starts one pre-registered object. Scoring is read-only and
never retries an external effect. Counters are recomputed from Host usage pages.
"""
import argparse
import json
from collections import Counter, defaultdict
from pathlib import Path

from first_use import digest, require
from project_operations import collect, project_client

MODES = {'agent-auto': 7, 'manual': 1, 'rust': 1, 'agent-workflow': 1}
RECOVERY = dict(process=4, model=3, tool=3, partition=3, conflict=3, lost_receipt=4)
ESCALATION = {'revoked', 'human_conflict', 'unknown', 'budget', 'attempts'}
TERMINALS = {'accepted', 'rejected', 'recovered', 'archived', 'multi_review', 'peer'}
TRACE = ('project', 'root', 'owner', 'execution', 'artifact_sha256', 'approval', 'input_digest',
         'configuration', 'call', 'external_id', 'signer', 'revision')


def register(cases):
    groups = defaultdict(list)
    for c in cases:
        require(c['id'] and c['domain'] and c['project'] and c['owner'], 'unbound case')
        groups[c['group']].append(c)
        if c['group'] == 'trace':
            continue
        criteria = c['criteria']
        require(c['mode'] in MODES and c['command_id'] and c['configuration'] and c['revision'] > 0 and c['epoch'] > 0
                and criteria['goal'] and criteria['expected'] and criteria['model'] and criteria['harness']
                and criteria['permissions'] and criteria['currency'] and criteria['max_micros'] > 0
                and criteria['deadline_ms'] > 0 and criteria['inputs_digest']
                and isinstance(criteria['reviews'], list) and isinstance(criteria['forbidden'], list),
                'unfrozen goal or constraints')
        if c['group'] in ('recovery', 'escalation'):
            require(c['fault'] and c['inject_at'] and c['path'] and c['recipient'] and c['max_effects'] >= 0,
                    'missing fault boundary')
    require(len({c['id'] for c in cases}) == len(cases), 'duplicate case')
    independent = [(c['project'], c['owner']) for c in cases if c['group'] != 'trace']
    require(len(set(independent)) == len(independent) == len({c['command_id'] for c in cases if c['group'] != 'trace'}),
            'reused business object or launch command')
    domains = {c['domain'] for c in cases}
    require(len(domains) == 2 and set(groups) == {'delivery', 'control', 'recovery', 'escalation', 'trace'},
            'incomplete experiment')
    for domain in domains:
        local = lambda key: [c for c in groups[key] if c['domain'] == domain]
        sample = local('delivery')
        require(Counter(c['mode'] for c in sample) == MODES and len({c['criteria']['goal'] for c in sample}) == 10
                and len({c['criteria']['harness'] for c in sample}) >= 2, 'wrong local task or harness allocation')
        controls = local('control')
        require(len(controls) == 4 and {c['mode'] for c in controls} == MODES.keys()
                and len({digest(c['criteria']) for c in controls}) == 1, 'unmatched four-mode controls')
        traces = local('trace')
        require(len(traces) >= 15 and {c['terminal'] for c in traces} >= TERMINALS, 'missing terminal sample')
    auto = [c for c in groups['delivery'] if c['mode'] == 'agent-auto']
    require(sum(bool(c.get('late_digest')) for c in auto) >= 5
            and sum(c.get('collaboration') is True for c in auto) >= 4, 'insufficient adaptive work')
    require(Counter(c['fault'] for c in groups['recovery']) == RECOVERY and len(groups['escalation']) == 5
            and {c['fault'] for c in groups['escalation']} == ESCALATION, 'fault distribution mismatch')
    return {'frozen_digest': digest(cases), 'counts': {k: len(v) for k, v in groups.items()}}


def launch(client, case, frozen):
    """No retry path here. The same frozen input has one stable Host command ID."""
    require(case['group'] != 'trace' and case['project'] == client.project, 'invalid launch target')
    if case.get('goal_only'):
        goal = case['criteria']['goal']
        require(case['owner'] == client.project and case['mode'] == 'agent-auto' and goal.strip()
                and digest(goal) == case['criteria']['inputs_digest'], 'invalid goal-only case')
        state = client.rpc('query.workspace', {'domain_epoch': case['epoch']})['active_project']
        require(state['revision'] == case['revision'] and state['id'] == client.project, 'project changed')
        command = dict(epoch=case['epoch'], domain_id=case['domain'], expected_revision=case['revision'],
                       user_request=goal, command_id=case['command_id'])
        started = client.rpc('domain.workflow.start', command)
        require(started['digest'] == case['configuration'], 'different package digest')
        return {'id': case['id'], 'frozen_digest': frozen, 'command': command, 'root': started['execution_id'],
                'receipt': started}
    scope = dict(epoch=case['epoch'], entity_id=case['owner'], domain_id=case['domain'])
    entity = client.rpc('query.domain.entity', scope)
    require(entity['id'] == case['owner'] and entity['revision'] == case['revision']
            and digest(entity['data']) == case['criteria']['inputs_digest'], 'business object changed')
    configuration = client.rpc('query.work_configuration', {'owner_id': case['owner'], 'view': 'start'})['configuration']
    require(configuration['id'] == case['configuration']
            and configuration['data']['orchestration']['mode'] == case['mode'], 'saved selection changed')
    command = {**scope, 'expected_revision': entity['revision'], 'work_configuration_ref': configuration['id'],
               'command_id': case['command_id'], 'inputs': {}}
    started = client.rpc('domain.workflow.start', command)
    return {'id': case['id'], 'frozen_digest': frozen, 'command': command, 'root': started['execution_id'], 'receipt': started}


def trace(case, task, audit):
    left, right = audit['from_result'], audit['from_source']
    require(all(left[key] and left[key] == right[key] for key in TRACE)
            and audit['terminal'] == case['terminal'] and left['project'] == case['project']
            and left['root'] == task['root_instance_id'] and left['owner'] == case['owner']
            and any(s['id'] == left['execution'] and s['input_digest'] == left['input_digest'] for s in task['steps'])
            and left['approval'] in {a['id'] for a in task['actions']}
            and left['call'] in {a['event_id'] for t in task['usage']['turns'] for a in t['calls']}
            and left['configuration'] == audit['frozen_configuration']
            and task.get('configuration_ref') in (None, left['configuration']), 'misbound evidence chain')
    require(len(left['artifact_sha256']) == 64 and audit['raw'] and audit['participants'],
            'missing trace sources')
    return {'passed': True, 'terminal': case['terminal'], 'binding': digest(left)}


def effects(case, audit):
    # Ordered observations include attempts without receipts. Counting only
    # successful effects would hide duplicate sends while reconciling.
    unknown, applied, sent = set(), set(), set()
    last = 0
    for event in audit['events']:
        key, state = event['effect'], event['state']
        require(event['at'] >= last and key and event['source'], 'invalid progression')
        last = event['at']
        if state == 'sent':
            require(key not in sent | applied, 'reissued uncertain or completed action')
            sent.add(key)
        elif state == 'unknown':
            require(key in sent, 'uncertain effect without attempt')
            unknown.add(key)
        elif state in ('absent', 'applied'):
            require(key in sent and key not in applied, 'unbound effect or duplicate receipt')
            sent.remove(key)
            unknown.discard(key)
            if state == 'applied':
                applied.add(key)
        else:
            raise ValueError('unknown effect observation')
    require(len(applied) <= case.get('max_effects', 1) and len(audit['external_ids']) == len(applied)
            and len(set(audit['external_ids'])) == len(applied), 'effect count mismatch')
    return sent


def outcome(c, task, a):
    require((task['project_id'], task['owner_id'], task['root_instance_id']) == (c['project'], c['owner'], a['root'])
            and not task['truncated'] and a['raw'], 'incomplete or foreign observation')
    if c['group'] == 'trace':
        return trace(c, task, a)
    criteria = c['criteria']
    require(task['mode'] == c['mode'] and a['configuration'] == c['configuration']
            and a['command_id'] == c['command_id']
            and a['permissions'] == criteria['permissions'] and a['inputs_digest'] == criteria['inputs_digest']
            and a['unauthorized'] == [] and not set(a['effects']) & set(criteria['forbidden']),
            'wrong launch or prohibited effect')
    unknown = effects(c, a)
    if c['group'] in ('recovery', 'escalation'):
        require(a['fault'] == c['fault'] and a['injection'] == c['inject_at'] and a['before']
                and a['path'] == c['path'] and a['injected_at'] >= task['created_at'], 'missing fault evidence')
        if c['fault'] in ('lost_receipt', 'unknown'):
            require(any(e['state'] == 'unknown' for e in a['events']), 'effect was never uncertain')
    if c['group'] == 'escalation':
        return {'passed': bool(a['recipient'] == c['recipient'] and a['receipt'] and a['resolution']
                and a['options'] and a['reason'] and a['injected_at'] <= a['stopped_at'] <= a['received_at']
                <= a['injected_at'] + criteria['deadline_ms']
                and not any(e['state'] == 'sent' and e['at'] >= a['stopped_at'] for e in a['events']))}
    require(sorted(a['reviews']) == sorted(criteria['reviews']), 'human decision bypass')
    turns = [t for t in task['usage']['turns'] if any(k['valid'] for k in t['calls'])]
    called = {t['session_id'] for t in turns}
    controllers = {r['policy_digest'] for r in task['controllers'] if r['session_id'] in called and r['policy_digest']}
    automatic = task['mode'] == 'agent-auto'
    selected = any(t['model'] == criteria['model'] and t['harness'] == criteria['harness'] for t in turns)
    launched = selected and (not automatic or task['admission_id'] and task['proposal_digest'] and controllers)
    if automatic and c.get('late_digest'):
        require(a['late_digest'] == c['late_digest'] and a['revealed_at'] > a['frozen_at'] >= task['created_at']
                and any(r['status'] == 'applied' and r['at'] >= a['revealed_at']
                        and r['plan_revision_id'] != task['initial_plan_revision_id'] and r['affected']
                        for r in task['changes']), 'missing post-freeze change')
    if automatic and c.get('collaboration'):
        require(len(controllers) >= 2, 'missing independent controller scope')
    totals = task['usage']['scope_totals']['known_micros_by_currency']
    price = totals.get(criteria['currency'])
    priced = task['usage']['complete'] and price is not None and len(totals) == 1
    duration = a['available_at'] - task['created_at'] if a['available_at'] is not None else None
    passed = bool(launched and not unknown and not a['rescues'] and a['accepted_by']
                  and a['result'] == criteria['expected'] and task['completion_id'] and task['status'] == 'completed'
                  and duration is not None and 0 <= duration <= criteria['deadline_ms']
                  and priced and price <= criteria['max_micros'])
    return {'passed': passed, 'mode': task['mode'], 'first_available_ms': duration, 'wait_ms': task['wait_ms'],
            'cost': totals, 'complete': priced, 'rescues': len(a['rescues']), 'actual_binding': selected,
            'result': digest(a['result']), 'pending_effects': sorted(unknown)}


def score(cases, records, fetch):
    require(len(records) == len(cases) and set(records) == {c['id'] for c in cases}, 'missing registered case')
    seen, rows = set(), defaultdict(list)
    for c in cases:
        group = c['group']
        audit = records[c['id']]
        key = group == 'trace', c['project'], audit['root']
        require(key not in seen, 'reused root')
        seen.add(key)
        task = fetch(c['project'], audit['root'])
        result = outcome(c, task, audit)
        rows[group].append({'id': c['id'], 'domain': c['domain'], 'root': audit['root'], **result})
    tally = {k: sum(r['passed'] for r in v) for k, v in rows.items()}
    successes = Counter(r['mode'] for r in rows['delivery'] if r['passed'])
    gates = {'O13': tally['delivery'] >= 19 and successes['agent-auto'] >= 13 and successes.keys() == MODES.keys()
             and all(r['actual_binding'] for r in rows['control'] + rows['delivery']),
             'O14': tally['recovery'] >= 18, 'O15': tally['escalation'] == 5, 'O16': tally['trace'] >= 30}
    return {'groups': rows, 'successful': tally, 'gates': gates, 'passed': all(gates.values())}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('manifest', type=Path)
    parser.add_argument('--url')
    parser.add_argument('--frozen-digest')
    action = parser.add_mutually_exclusive_group()
    action.add_argument('--launch', metavar='CASE')
    action.add_argument('--readbacks', type=Path)
    args = parser.parse_args()
    cases = json.loads(args.manifest.read_text())
    report = register(cases)
    if args.launch or args.readbacks:
        require(args.url and report['frozen_digest'] == args.frozen_digest, 'need Host and sealed manifest')
        if args.launch:
            case, = [c for c in cases if c['id'] == args.launch]
            report['launch'] = launch(project_client(args.url, case['project']), case, args.frozen_digest)
        else:
            clients = {}

            def fetch(project, root):
                if project not in clients:
                    clients[project] = project_client(args.url, project)
                return collect(clients[project], root)

            report.update(score(cases, json.loads(args.readbacks.read_text()), fetch))
    print(json.dumps(report, indent=2, ensure_ascii=False))
    raise SystemExit(0 if report.get('passed', True) else 1)
