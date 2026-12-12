"""Fail closed before booting a test Host, including on a resumed delivery."""
import json
import re
from collections import Counter


def require(condition, message):
    if not condition:
        raise ValueError(message)


def is_self_target(repository, branch, revision):
    return bool(repository == 'xfork24/devdesk' and
            re.fullmatch(r'codex/teams-live-g1-[a-z0-9][a-z0-9-]{0,75}', branch or '') and
            re.fullmatch('[0-9a-f]{40}', revision or ''))


def delivery_target(repository, branch, revision):
    result = {'repository': repository, 'mainline': branch}
    if repository == 'xfork24/devdesk':
        require(is_self_target(repository, branch, revision),
                'Self delivery needs an isolated teams-live-g1 branch and exact initial commit')
        result['branch_namespace'] = branch
    else:
        require(repository == 'xfork24/devdesk-integration-test', 'Unknown test repository')
    return result


def verify_target(connection, revision, directory, resume):
    if resume:
        saved = json.loads((directory / 'context.json').read_text())
        require((saved['github_repo'], saved['mainline'], saved.get('initial_sha'), saved.get('branch_namespace'))
                == (connection['repository'], connection['mainline'], revision, connection.get('branch_namespace')),
                'Resume must retain the same repository, branch, namespace and initial commit')
    branch = connection.get('branch_namespace')
    if branch:
        policy = directory / 'data/core/github-publication-policy.json'
        require(not policy.is_symlink(), 'Publication policy must be local')
        targets = json.loads(policy.read_text())['targets']
        require(len(targets) == 2 and len({t['actor_id'] for t in targets}) == 1 and
                all(t['repository'] == connection['repository'] and type(t['actor_id']) is int and
                    t['actor_id'] > 0 for t in targets) and
                {t['branch'] for t in targets} == {branch, branch + '-features/*'},
                'Policy must permit only the isolated target and its own feature branches')


def usage_snapshot(client, root):
    """Verify project-scoped pages and retain raw provider and missing-cost evidence."""
    for attempt in range(3):
        pages, turns, totals, currency = [], set(), Counter(), Counter()
        params = {'view': 'usage', 'root_instance_id': root, 'limit': 50}
        while True:
            try:
                page = client.rpc('query.sessions', params.copy())
            except RuntimeError as error:
                if ': usage_snapshot_changed:' not in str(error) or attempt == 2:
                    raise
                break
            pages.append(page)
            scope = page['scope_totals']
            require(page['project_id'] == client.project and scope == pages[0]['scope_totals'],
                    'Usage scope or total changed')
            require(page['complete'] == (scope['turn_count'] > 0 and scope['unknown_cost_turns'] == 0)
                    and page['cost_micros_by_currency'] ==
                    (scope['known_micros_by_currency'] if page['complete'] else None),
                    'Missing cost must stay unknown')
            for turn in page['turns']:
                require(turn['turn_id'] not in turns, 'Duplicate usage turn')
                turns.add(turn['turn_id'])
            subtotal = dict(page['page_totals'])
            require(len(page['turns']) == subtotal['turn_count'], 'Usage page count mismatch')
            currency.update(subtotal.pop('known_micros_by_currency'))
            totals.update(subtotal)
            if page['next_cursor'] is None:
                require(dict(totals, known_micros_by_currency=dict(currency)) == scope, 'Usage totals mismatch')
                return pages
            require(page['turns'], 'Empty nonterminal usage page')
            params['cursor'] = page['next_cursor']
