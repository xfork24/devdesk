"""Compare exact first-parent changes against sealed independent test selections (O19)."""
import argparse
from collections import Counter
from pathlib import Path
import json
import re

from run import digest, git, read_json, verified

FAULTS = {'contract': {'public-ingress', 'ownership'}, 'performance': {'release-navigation', 'release-handoffs'},
          'empty': set(), 'missing': set()}


def require(value, why):
    if not value:
        raise ValueError(why)


def compare(impact, review, changed):
    head = impact['source']['head']
    require(review['head'] == head and review['reviewer'] and review['reviewer'] != review['author']
            and review['blind'] is True and review['required'], 'missing independent review')
    require(set(impact['owners']) == set(changed) and changed, 'different candidate paths')
    expected, selected = set(review['required']), set(impact['checks'])
    layers = sorted({v.split('-')[0] for v in impact['owners'].values() if v})
    require(set(review['layers']) <= set(layers), 'unrelated layer')
    return {'head': head, 'layers': review['layers'], 'missing': sorted(expected - selected),
            'extra': sorted(selected - expected), 'uncovered': sorted(k for k in selected
            if impact['execution'].get(k) != 'passed'), 'reviewer': review['reviewer']}


def audit(root, blind, evidence):
    start, end = blind['start'], blind['end']
    require(all(re.fullmatch('[0-9a-f]{40}', x) for x in (start, end)), 'need exact commit ids')
    history = git('rev-list', '--reverse', '--first-parent', f'{start}..{end}').decode().splitlines()
    require(len(history) >= 10 and [r['head'] for r in blind['reviews']] == history, 'skipped candidate')
    counts = Counter()
    comparisons = []
    for review in blind['reviews']:
        head = review['head']
        directory = (root / head).resolve()
        impact = read_json(directory / 'impact.json')
        source = read_json(directory / 'identity.json')['source']
        parent = git('rev-parse', head + '^1').decode().strip()
        require(source['profile'] == 'full' and source['head'] == head and source['baseline'] == parent == start
                and source == impact['source'], 'wrong source or nonconsecutive baseline')
        changed = git('diff', '--no-renames', '--name-only', '-z', start, head).decode().split('\0')[:-1]
        impact['execution'] = {name: verified(directory, name, source)['status'] for name in impact['checks']}
        row = compare(impact, review, changed)
        counts.update(set(row['layers']))
        comparisons.append(row)
        start = head
    require(all(counts[layer] >= 3 for layer in ('L0', 'L1', 'L2', 'L3')), 'extend the series for missing layers')
    require(set(evidence) == set(FAULTS), 'missing fault exercise')
    rejected = {}
    for kind, allowed in FAULTS.items():
        fixture = evidence[kind]
        directory = Path(fixture['output']).resolve()
        require(directory not in rejected.values(), 'reused injection')
        step = fixture['step']
        source = read_json(directory / 'identity.json')['source']
        require(source['head'] in history and (not allowed or step in allowed), 'injection outside cohort')
        row = verified(directory, step, source)
        if kind == 'empty':
            require(row['status'] == 'insufficient' and row.get('counts', {}).get('passed') == 0,
                    'zero-test rejection not observed')
        elif kind == 'missing':
            require(row['status'] == 'insufficient' and (row.get('missing_evidence')
                    or row.get('reason', '').startswith('missing')), 'missing evidence rejection not observed')
        else:
            require(row['status'] == 'failed' and row.get('exit_code') and fixture['failure_marker']
                    and fixture['failure_marker'] in (directory / row['log']).read_text(errors='replace'),
                    'injected failure not observed')
        rejected[kind] = directory
    return {'candidates': comparisons, 'layers': counts, 'injections': sorted(rejected),
            'passed': all(not row['missing'] and not row['uncovered'] for row in comparisons)}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('blind', type=Path)
    parser.add_argument('--frozen-digest')
    parser.add_argument('--root', type=Path)
    parser.add_argument('--faults', type=Path)
    args = parser.parse_args()
    report = {'frozen_digest': digest(args.blind)}
    if args.root or args.faults:
        require(args.faults and args.root and args.frozen_digest == report['frozen_digest'], 'blind review changed')
        report.update(audit(args.root, read_json(args.blind), read_json(args.faults)))
    print(json.dumps(report, ensure_ascii=False, indent=2))
    raise SystemExit(0 if report.get('passed', True) else 1)
