"""Recheck O20 admission receipts, then score disjoint O21/O22 operational workloads.

Read-only. No approvals, evaluation runs or release actions are started here.
"""
import argparse
import json
import time
from collections import Counter
from pathlib import Path

from first_use import digest, require
from project_operations import collect, project_client


def lineage(detail, kind):
    """A successful trial cannot stand in for a later load or acknowledgement."""
    d = detail['data']
    origin = d['origin']
    require((origin.get('instance_id') and origin.get('failure')) or
            (origin.get('kind') == 'discussion' and origin.get('turn_id') and origin.get('experience')),
            'missing original failure or Agent Experience')
    require(not detail.get('rollback') and not (detail.get('restore') or {}).get('data', {}).get('rollback'),
            'reverted candidate')
    proposal, proof = d['proposal_output'], d['independent_review']
    reviewer, receipt, report = proof['output'], proof['receipt'], d['evaluation_report']
    require(d['status'] == 'finished' and d['outcome'] in ('accepted', 'rerun_confirmed')
            and report['decision'] == 'eligible' and receipt['approve'] is True
            and receipt['candidate_digest'] == d['candidate_digest'] and receipt['request_id'] == detail['id']
            and receipt['evidence_digest'] and reviewer['read_only'] is True
            and proposal['agent_revision_id'] == d['policy']['proposer_ref']
            and reviewer['agent_revision_id'] == d['policy']['evaluation']['reviewer_ref']
            and all(proposal[k] and reviewer[k] and proposal[k] != reviewer[k]
                    for k in ('agent_revision_id', 'session_id', 'turn_id'))
            and proposal['model_identity']['family'].casefold() != reviewer['model_identity']['family'].casefold(),
            'missing independent admission')
    counts = Counter(case['class'] for case in report['cases'])
    require(counts['original'] == 1 and counts['retained'] >= 2 and counts['holdout'] >= 2
            and report['interventions'] == 0 and report['tokens'] is not None
            and all(case['candidate']['successes'] == case['candidate']['attempts']
                    == case['baseline']['attempts'] >= 3
                    and (case['class'] != 'retained' or case['baseline']['successes'] == case['baseline']['attempts'])
                    and (case['class'] != 'original' or 3 * case['baseline']['successes'] <= case['baseline']['attempts'])
                    for case in report['cases']), 'incomplete paired evaluation')
    samples = d['baseline_verification'] + d['verification']
    runs = {r['run_id'] for r in samples}
    require(len(runs) == len(samples) == 2 * sum(c['baseline']['attempts'] for c in report['cases']),
            'reused trial execution')
    require(d['feedback_output']['output_id'] and d['feedback_output']['agent_revision_id']
            and d['proposal_execution_id'] and d['feedback_execution_id'] and proof['run_id'], 'missing feedback')
    if kind == 'platform':
        release = d['release']
        require(d['delivery_execution_id'] and d['delivery_receipt'] and release['verification_digest']
                and release['candidate']['signature'] and release['candidate']['source']
                and d['candidate_ref'] == release['candidate']['sha256']
                == release['adoption']['subject'] == release['rerun']['subject']
                and release['rerun']['probe_digest'] and release['adoption']['challenge'] != release['rerun']['challenge'],
                'missing release chain')
        return {'candidate': d['candidate_ref'], 'probe': release['rerun']['probe_digest']}
    adoption, use = d['adoption'], d['use_receipt']
    require(adoption['request_id'] == detail['id'] and adoption['candidate_digest'] == d['candidate_digest']
            and adoption['selection_id'] != adoption['previous_selection_id'] and use['run_id']
            and use['plan_revision_id'] and use.get('passed', True) is True, 'unusable adoption')
    if kind == 'skill':
        require(adoption['skill_ref'] == d['candidate_ref'] == use['skill_ref']
                and adoption['agent_ref'] == use['agent_output']['agent_revision_id'], 'skill binding mismatch')
        subjects = [adoption['previous_agent_ref'], adoption['agent_ref']]
    else:
        require(adoption['workflow_ref'] == d['candidate_ref'] == use['workflow_ref'], 'workflow binding mismatch')
        subjects = [adoption['previous_workflow_ref'], adoption['workflow_ref']]
    for key in (use['run_id'], d['proposal_execution_id'], d['feedback_execution_id'], proof['run_id']):
        require(key not in runs, 'reused execution in adoption chain')
        runs.add(key)
    return {'subjects': subjects, 'candidate': d['candidate_ref'], 'kind': kind, 'use': use['run_id'],
            'selections': [adoption['previous_selection_id'], adoption['selection_id']],
            'trial_inputs': [digest(case['inputs']) for case in d['policy']['verification_cases']],
            'excluded_runs': sorted(runs)}


def register(plan):
    groups = plan['groups']
    require(Counter(g['kind'] for g in groups) == {'workflow': 1, 'skill': 1, 'team': 2}
            and len({g['project'] for g in groups if g['kind'] == 'team'}) == 2
            and len({g['id'] for g in groups}) == 4, 'incomplete independent cohorts')
    inputs = set()
    for g in groups:
        require(g['project'] and g['currency'] and g['max_micros'] > 0 and 3 <= g['repetitions'] <= 12
                and len(g['cases']) >= 10 and g['assessor'], 'unfrozen cohort')
        for c in g['cases']:
            require(c['inputs_digest'] and c['environment_digest'] and c['criteria']
                    and c['inputs_digest'] not in inputs, 'reused or incomplete case')
            inputs.add(c['inputs_digest'])
        if g['kind'] == 'team':
            require(g['metric'] in ('failures', 'interventions') and g['adopted_at'] > 0
                    and len({r['role'] for r in g['cycles']}) >= 3
                    and all(r['first'] != r['second'] for r in g['cycles']), 'team cycle missing')
        else:
            require(g['request'], 'missing request')
    require(all(plan[k]['project'] and plan[k]['request'] for k in ('platform', 'rejection', 'rollback')),
            'missing control')
    return {'frozen_digest': digest(plan), 'unique_tasks': len(inputs)}


def compare(group, chain, observations, read, seen):
    """Follow the same alternating slot order as EvaluationPlan::slot across cases."""
    n = group['repetitions']
    require(len(observations) == 2 * n * len(group['cases']), 'missing paired executions')
    totals = [0, 0]
    cost = [0, 0]
    passed, critical = set(range(len(group['cases']))), []
    previous = -1
    for ordinal, obs in enumerate(observations):
        pair = ordinal // 2
        index = pair // n
        side = (pair + ordinal) % 2
        case = group['cases'][index]
        run = obs['run_id']
        require(run and run not in seen and obs['ordinal'] == ordinal
                and obs['assessor'] == group['assessor'] and obs['evidence'] and obs['criteria'] == case['criteria']
                and type(obs['passed']) is bool and type(obs['critical']) is bool
                and type(obs['interventions']) is int and obs['interventions'] >= 0, 'replayed or malformed observation')
        seen.add(run)
        actual = read(run)
        require(actual['started'] >= previous and actual['subject'] == chain['subjects'][side]
                and actual['environment_digest'] == case['environment_digest']
                and actual['inputs_digest'] == case['inputs_digest']
                and (not obs['passed'] or actual['completed']), 'wrong subject, order or environment')
        previous = actual['started']
        require(actual['currency'] == group['currency'] and type(actual['cost']) is int and actual['cost'] >= 0,
                'missing or incomparable cost')
        cost[side] += actual['cost']
        totals[side] += obs['interventions'] if group.get('metric') == 'interventions' else int(not obs['passed'])
        if side and not obs['passed']:
            passed.discard(index)
        if side and obs['critical']:
            critical.append(run)
    success = len(passed) * 10 >= 9 * len(group['cases'])
    if group['kind'] == 'team':
        success = totals[0] > 0 and 5 * totals[1] <= 4 * totals[0]
    return {'passed': success and not critical and sum(cost) <= group['max_micros'],
            'tasks': len(group['cases']), 'successful': len(passed), 'repetitions': n,
            'counts': totals, 'critical': critical, 'micros': cost, 'currency': group['currency']}


def read_run(client, kind, run):
    task = collect(client, run)
    row = client.rpc('query.workflow_instance', {'id': run})['record']
    data = row['data']
    require(row['id'] == run and data['active_plan_revision_id'] == task['plan_revision_id']
            and task['usage']['complete'] and not task['truncated'], 'incomplete or changed execution')
    price = task['usage']['scope_totals']['known_micros_by_currency']
    require(len(price) == 1, 'costs require independent currency groups')
    currency, cost = next(iter(price.items()))
    calls = task['usage']['turns']
    if kind == 'skill':
        agents = {t['agent'] for t in calls if t['step_execution_id']}
        require(len(agents) == 1, 'skill comparison must isolate the evaluated agent')
        subject = next(iter(agents))
    elif kind == 'workflow':
        subject = data['workflow_ref']
    else:
        subject = data['plan']['work_configuration_ref']
    frozen = data['plan']
    require(all(t['harness'] and t['model_revision_id'] and t['provider'] for t in calls), 'unbound model')
    environment = {'models': sorted({(t['harness'], t['model_revision_id'], t['provider']) for t in calls}),
                   'permissions': sorted(digest(lock) for lock in frozen['permission_locks'].values()),
                   'selection': frozen['execution_selection'], 'bindings': frozen['tool_bindings']}
    return {'started': task['created_at'], 'subject': subject, 'completed': bool(task['completion_id']),
            'inputs_digest': digest(data['inputs']), 'environment_digest': digest(environment),
            'currency': currency, 'cost': cost}


def package_adoption(project, pinned, receipt, current):
    """An identical content hash after rollback is still a different adoption."""
    preview, applied = receipt['preview'], receipt['applied']
    require(preview['action'] == 'adopt' and preview['project_id'] == project and applied == pinned
            and receipt['preview_digest'] == digest(preview) and preview['package_digest']
            and preview['authoring']['model_sha256'] and current['id'] == pinned['id']
            and current['content_hash'] == pinned['hash'] and current.get('supersedes') == preview['selection_id']
            and current['data']['role_agent_bindings'] == preview['role_agent_bindings'],
            'adoption replaced or rolled back')


def score(plan, evidence, url):
    clients, chains, excluded, trials = {}, {}, set(), set()

    def client(ref):
        project = ref['project']
        if project not in clients:
            clients[project] = project_client(url, project)
        return clients[project]

    def detail(ref):
        value = client(ref).rpc('query.workflow_improvement', {'id': ref['request']})
        require(value['id'] == ref['request'], 'wrong improvement')
        return value

    platform = lineage(detail(plan['platform']), 'platform')
    rejected = detail(plan['rejection'])['data']
    require(rejected['outcome'] == 'rejected' and not rejected.get('adoption') and not rejected.get('use_receipt'),
            'rejection unexpectedly active')
    restored = detail(plan['rollback'])
    undo = client(plan['rollback']).rpc('query.workflow_instance', {'id': evidence['rollback_run']})['record']
    require(restored.get('rollback') and undo['data']['workflow_ref'] == restored['data']['adoption']['previous_workflow_ref']
            and undo['data']['status'] == 'completed' and undo['id'] != restored['data']['use_receipt']['run_id']
            and undo['data']['plan']['work_configuration_ref'] == restored['rollback']['selection_id'],
            'rollback not loaded')
    excluded.add(undo['id'])
    for g in plan['groups']:
        def accepted(key, kind, role=None):
            record = detail({'project': g['project'], 'request': key})
            facts = lineage(record, kind)
            if role:
                data = record['data']
                require(role in (data['adoption'].get('role_ref'),
                                 (data['origin'].get('manager') or {}).get('role_ref'),
                                 (data['policy'].get('matching') or {}).get('role_ref')),
                        'unrelated role in team cycle')
            require(g['assessor'] != record['data']['policy']['proposer_ref'], 'proposer scores own work')
            trials.update(facts['trial_inputs'])
            excluded.update(facts['excluded_runs'])
            return facts
        if g['kind'] != 'team':
            chains[g['id']] = accepted(g['request'], g['kind'])
            continue
        roles = set()
        for cycle in (1, 2):
            for row in g['cycles']:
                key = row['first' if cycle == 1 else 'second']
                require(key not in roles, 'reused team cycle')
                roles.add(key)
                adoption = accepted(key, row['kind'], row['role'])
                if cycle == 1 and row is g['cycles'][0]:
                    baseline = adoption['selections'][0]
                    current = baseline
                require(current == adoption['selections'][0], 'broken version handoff')
                current = adoption['selections'][1]
        chains[g['id']] = {'subjects': [baseline, current]}
    require(not any(c['inputs_digest'] in trials for g in plan['groups'] for c in g['cases']),
            'training or evaluation data reused as unseen work')
    results = {}
    for g in plan['groups']:
        obs = evidence['groups'][g['id']]
        result = compare(g, chains[g['id']], obs['samples'], lambda run: read_run(client(g), g['kind'], run), excluded)
        if g.get('package'):
            current = client(g).rpc('query.project_configuration')['configuration']
            package_adoption(g['project'], g['package'], obs['package_receipt'], current)
        if g['kind'] == 'team':
            require(obs['handoff'] and obs['conflict'] and obs['refusal'], 'team feedback missing')
            pending = []
            for day in (7, 30):
                check = obs['reviews'].get(str(day))
                if (not check or not g['adopted_at'] + day * 86400000 <= check['at'] <= time.time_ns() // 1000000
                        or not check['source']):
                    pending.append(day)
                    continue
                require(0 <= check['recurrences'] <= check['used'] <= check['applicable']
                        and check['declined'] >= 0 and check['fallbacks'] >= 0, 'invalid retention counts')
                if not check['used']:
                    pending.append(day)
            result['pending_reviews'] = pending
            result['passed'] &= not pending
        results[g['id']] = result
    return {'groups': results, 'platform': platform, 'passed': all(r['passed'] for r in results.values())}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('manifest', type=Path)
    parser.add_argument('--url')
    parser.add_argument('--readbacks', type=Path)
    parser.add_argument('--frozen-digest')
    args = parser.parse_args()
    manifest = json.loads(args.manifest.read_text())
    report = register(manifest)
    if args.readbacks:
        require(args.url and args.frozen_digest == report['frozen_digest'], 'manifest changed')
        report.update(score(manifest, json.loads(args.readbacks.read_text()), args.url))
    print(json.dumps(report, ensure_ascii=False, indent=2))
    raise SystemExit(0 if report.get('passed', True) else 1)
