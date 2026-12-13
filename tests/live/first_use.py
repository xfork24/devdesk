"""Register independent U1-U5 tasks before observation and audit first-attempt outcomes."""
import argparse
import hashlib
import json
from collections import Counter
from pathlib import Path
from statistics import median

TASKS = {
    'U1': ('确认冲突规则和实例', ('rule_revision', 'example', 'confirmation')),
    'U2': ('从目标发起工作', ('goal', 'plan_revision', 'first_dispatch')),
    'U3': ('解释变化及责任方', ('new_fact', 'affected_delivery', 'next_owner')),
    'U4': ('拒绝错交或转交', ('decision', 'reason', 'recipient_inbox')),
    'U5': ('打开成果并反馈', ('delivery', 'feedback', 'recipient')),
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(value):
    canonical = json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(',', ':'), allow_nan=False)
    return hashlib.sha256(canonical.encode()).hexdigest()


def check_roster(roster):
    """No names, prompts with hints or production material in a public report."""
    people = roster['participants']
    groups = Counter(person['group'] for person in people)
    require(len(groups) == 2 and sorted(groups.values()) == [5, 5], 'need two independent groups of five')
    excluded = set(roster['rehearsal']) | set(roster['developers']) | set(roster['observers'])
    require(len(set(roster['observers'])) == len(roster['observers']) == 2, 'need two distinct observers')
    require(len({p['id'] for p in people}) == 10, 'duplicate participant')
    seen = set()
    for user in people:
        require(user['id'] and user['id'] not in excluded and user['consented'] is True
                and user['trained'] is False, 'ineligible participant')
        require(sorted(user['order']) == sorted(TASKS), 'missing or repeated task')
        for key in TASKS:
            case = user['cases'][key]
            require(case['object'] and case['role'] and case['time_limit_ms'] > 0
                    and case['start'] and case['finish'], 'missing task boundary')
            require(case['object'] not in seen, 'each case must start from an independent object')
            seen.add(case['object'])
    for group in groups:
        for index in range(len(TASKS)):
            require({p['order'][index] for p in people if p['group'] == group} == TASKS.keys(),
                    'rotate task positions within each cohort')
    return {'roster_digest': digest(roster), 'participants': 10, 'attempts': 50}


def first_result(case, task, row, observers):
    require(row['attempt'] == 1 and row['started_ms'] <= row['ended_ms'], 'invalid first attempt')
    require(row['notes'] and row['readback'] and set(row['judgements']) == set(observers),
            'missing observation or business readback')
    votes = list(row['judgements'].values())
    require(all(type(v) is bool for v in votes), 'invalid verdict')
    if votes[0] != votes[1]:
        ruling = row['ruling']
        require(ruling['reviewer'] and ruling['reviewer'] not in observers and ruling['evidence']
                and type(ruling['correct']) is bool, 'unresolved independent review')
        correct = ruling['correct']
    else:
        correct = votes[0]
    duration = row['ended_ms'] - row['started_ms']
    require(type(row['ease']) is int and 1 <= row['ease'] <= 7, 'invalid task ease')
    require(type(row['helped']) is bool and type(row['critical']) is bool, 'missing safety or help observation')
    signals = row['signals']
    passed = (correct and not row['critical'] and not row['helped'] and duration <= case['time_limit_ms']
              and row['object'] == case['object'] and row['role'] == case['role']
              and row['start'] == case['start'] and row['finish'] == case['finish']
              and all(signals.get(field) for field in TASKS[task][1])
              and (task != 'U2' or signals.get('mode') == 'agent_auto'))
    return {'passed': passed, 'time_ms': duration, 'ease': row['ease'], 'helped': row['helped'],
            'critical': row['critical'], 'readback': row['readback'], 'object': row['object'],
            'role': row['role'], 'timed_out': duration > case['time_limit_ms'], 'disputed': votes[0] != votes[1],
            'failure_category': None if passed else row.get('failure_category', 'unreviewed')}


def breakdown(results, by):
    output = {}
    for item in results:
        key = item[by]
        if key in output:
            continue
        rows = [r for r in results if r[by] == key]
        output[key] = {'attempts': len(rows), 'successes': sum(r['passed'] for r in rows),
                       'helped': sum(r['helped'] for r in rows), 'timeouts': sum(r['timed_out'] for r in rows),
                       'median_ease': median(r['ease'] for r in rows), 'median_ms': median(r['time_ms'] for r in rows),
                       'failures': Counter(r['failure_category'] for r in rows if not r['passed'])}
    return output


def score(roster, rows, frozen_digest):
    require(check_roster(roster)['roster_digest'] == frozen_digest, 'roster or criteria changed')
    require(len(rows) == 50, 'incomplete registered sample')
    results = []
    for person in roster['participants']:
        sample = sorted((r for r in rows if r['participant'] == person['id']), key=lambda r: r['started_ms'])
        require([r['task'] for r in sample] == person['order'], 'wrong order, missing or extra attempt')
        for row in sample:
            key = row['task']
            result = first_result(person['cases'][key], key, row, roster['observers'])
            results.append({'participant': person['id'], 'group': person['group'], 'task': key, **result})
    counts = Counter(r['task'] for r in results if r['passed'])
    ease = median(r['ease'] for r in results)
    return {'breakdown': {k: breakdown(results, k) for k in ('participant', 'group', 'task')},
            'roster_digest': frozen_digest, 'successes': counts.total(), 'by_task': dict(counts),
            'median_ease': ease, 'results': results,
            'passed': counts.total() >= 45 and all(counts[t] >= 9 for t in TASKS)
            and not any(r['critical'] or r['failure_category'] == 'unreviewed' for r in results) and ease >= 6}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('roster', type=Path)
    parser.add_argument('--observations', type=Path)
    parser.add_argument('--frozen-digest')
    args = parser.parse_args()
    registration = json.loads(args.roster.read_text())
    result = (score(registration, json.loads(args.observations.read_text()), args.frozen_digest)
              if args.observations else check_roster(registration))
    print(json.dumps(result, ensure_ascii=False, indent=2))
    raise SystemExit(0 if result.get('passed', True) else 1)
