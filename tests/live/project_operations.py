"""Fetch the project worklist, verify per-call estimates and reconcile alerts.

Reads through Host RPC only. Local summaries never authorize retries or spending.
"""
import argparse
import json
from collections import Counter
from pathlib import Path
from urllib.parse import urlencode


def project_client(url, project):
    """Use the same project-specific epoch as the browser, including for restricted grants."""
    from client import Client
    client = Client(url, project)
    query = urlencode({'self': 1, 'project_id': project})
    with client.http.open(f'{url}/session/audit?{query}', timeout=15) as response:
        access = json.load(response)
    if access.get('grant') and access['grant']['project_id'] != project:
        raise ValueError('session belongs to a different project')
    client.domain_epoch = access.get('domain_epoch')
    return client


def estimate(rate, counts):
    """Recompute the frozen rate independently from integer delta counters."""
    if not rate:
        return None
    if not rate.get('revision') or rate['rule'] != 'micros_per_million_half_up_v1':
        raise ValueError('price revision or rule missing')
    size = counts['inputTokens']
    read, write = counts['cachedInputTokens'], counts.get('cacheWriteInputTokens', 0)
    out = counts['outputTokens']
    if (size + out != counts['totalTokens'] or min(size - read - write, read, write, out) < 0
            or not 0 <= (counts.get('reasoningOutputTokens') or 0) <= out):
        raise ValueError('invalid model counters')
    tier = next(t for t in rate['tiers'] if t.get('through_input_tokens') is None
                or size <= t['through_input_tokens'])
    if write and tier.get('cache_write_input') is None:
        return None
    amount = ((size - read - write) * tier['input'] + read * tier['cached_input']
              + write * (tier.get('cache_write_input') or 0) + out * tier['output'])
    return (amount + 500_000) // 1_000_000


def collect(client, root):
    params = {'view': 'operations', 'root_instance_id': root}
    turns, events, costs = {}, set(), Counter()
    calls = unknown = 0
    while True:
        page = client.rpc('query.project_workflow_summary', params)
        if page['project_id'] != client.project or len(page['tasks']) != 1:
            raise ValueError('root not in selected project')
        item, = page['tasks']
        if item['root_instance_id'] != root:
            raise ValueError('wrong root')
        usage = item['usage']
        if 'snapshot' not in params:
            params['snapshot'] = page['snapshot']
            first, totals = item, usage['scope_totals']
        elif page['snapshot'] != params['snapshot'] or usage['scope_totals'] != totals:
            raise ValueError('mixed worklist snapshots')
        for turn in usage['turns']:
            if turn['root_instance_id'] != root or turn['turn_id'] in turns:
                raise ValueError('duplicate or misattributed turn')
            turns[turn['turn_id']] = turn
            unknown += int(turn['unknown_reason'] is not None)
            for call in turn['calls']:
                if call['event_id'] in events:
                    raise ValueError('replayed source event')
                events.add(call['event_id'])
                if not call['valid']:
                    if call.get('cost_micros') is not None:
                        raise ValueError('invalid call was billed')
                    continue
                calls += 1
                amount = estimate(turn['pricing'], call['usage']['last'])
                if amount != call['cost_micros']:
                    raise ValueError('price mismatch')
                if amount is not None:
                    costs[turn['pricing']['currency']] += amount
        if not usage['next_cursor']:
            break
        if not usage['turns']:
            raise ValueError('empty accounting continuation')
        params['cursor'] = usage['next_cursor']
    if (len(turns) != totals['turn_count'] or calls != totals['observed_calls']
            or dict(costs) != totals['known_micros_by_currency']
            or unknown != totals['unknown_cost_turns']
            or usage['complete'] != (len(turns) > 0 and unknown == 0)):
        raise ValueError('usage scope mismatch')
    first['usage'] = {k: v for k, v in usage.items() if k not in ('page_totals', 'next_cursor')}
    first['usage']['turns'] = list(turns.values())
    return {**first, 'project_id': client.project, 'snapshot': params['snapshot']}


def summarize(tasks):
    """One result per root, including incomplete and cancelled work in denominators."""
    seen = set()
    costs, statuses, modes = Counter(), Counter(), Counter()
    accepted, incomplete = 0, []
    for task in tasks:
        key = task['project_id'], task['root_instance_id']
        if key in seen:
            raise ValueError('duplicate root')
        seen.add(key)
        statuses[task['status']] += 1
        modes[task['mode']] += 1
        if task.get('delivery_ms') is not None and task.get('completion_id'):
            accepted += 1
        usage = task['usage']
        costs.update(usage['scope_totals']['known_micros_by_currency'])
        if not usage['complete']:
            incomplete.append(key)
    return {'roots': len(seen), 'workflow_accepted': accepted, 'by_status': statuses, 'by_mode': modes,
            'known_micros': costs, 'unpriced_roots': incomplete,
            'estimated_micros_per_acceptance': None if incomplete or not accepted
            else {c: v / accepted for c, v in costs.items()}}


def changes(previous, tasks):
    """Compare the same registered roots. Absence of a root never clears an alert."""
    history = dict(previous)
    events = []
    for task in tasks:
        key = json.dumps([task['project_id'], task['root_instance_id']])
        old, new = set(history.get(key, [])), set(task['alerts'])
        for alert in sorted(old ^ new):
            events.append({'project_id': task['project_id'], 'root_instance_id': task['root_instance_id'],
                           'alert': alert, 'state': 'open' if alert in new else 'resolved',
                           'snapshot': task['snapshot'], 'progress_at': task['last_progress_at']})
        history[key] = sorted(new)
    return {'active': history, 'transitions': events}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('url')
    parser.add_argument('project')
    parser.add_argument('root', nargs='+')
    parser.add_argument('--previous', type=Path)
    args = parser.parse_args()
    client = project_client(args.url, args.project)
    samples = [collect(client, root) for root in args.root]
    previous = json.loads(args.previous.read_text())['alerts']['active'] if args.previous else {}
    print(json.dumps({'tasks': samples, 'summary': summarize(samples),
                      'alerts': changes(previous, samples)}, ensure_ascii=False, indent=2))
