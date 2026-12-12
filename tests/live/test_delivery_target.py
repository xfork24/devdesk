"""The real delivery probe must enforce its target even under python -O."""
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock
from delivery_target import delivery_target, usage_snapshot, verify_target
from engineering_evidence import check_scope


class DeliveryTargetTests(unittest.TestCase):
    def test_guard_on_first_run_and_resume(self):
        repo, branch, sha = 'xfork24/devdesk', 'codex/teams-live-g1-abc', 'a' * 40
        external = 'xfork24/devdesk-integration-test'
        check_scope(dict(github_repo=external, branch_namespace=None), external)
        for args in [(repo, 'main', sha), (repo, branch + '/main', sha), (repo, 'codex/teams-live-other', sha),
                     ('unrelated/test', branch, sha), (repo, branch, 'HEAD')]:
            with self.assertRaises(ValueError):
                delivery_target(*args)
        connection = delivery_target(repo, branch, sha)
        with tempfile.TemporaryDirectory() as d:
            directory = Path(d)
            path = directory / 'data/core/github-publication-policy.json'
            path.parent.mkdir(parents=True)
            targets = [dict(repository=repo, actor_id=42, branch=b) for b in (branch, branch + '-features/*')]
            path.write_text(json.dumps(dict(targets=targets)))
            verify_target(connection, sha, directory, False)
            (directory / 'context.json').write_text(json.dumps(dict(github_repo=repo, mainline=branch,
                                                                    initial_sha=sha, branch_namespace=branch)))
            verify_target(connection, sha, directory, True)
            with self.assertRaises(ValueError):
                verify_target(connection, 'b' * 40, directory, True)
            path.write_text(json.dumps(dict(targets=targets + [dict(targets[0], branch='main')])))
            with self.assertRaises(ValueError):
                verify_target(connection, sha, directory, False)

    def test_usage_restarts_on_change_and_counts_missing_cost_once(self):
        client = Mock(project='p')
        part = dict(turn_count=1, unknown_cost_turns=1, known_micros_by_currency={})
        page = dict(project_id='p', turns=[dict(turn_id='1')], next_cursor={'after': '1'},
                    scope_totals=dict(part, turn_count=2, unknown_cost_turns=2),
                    page_totals=part, complete=False, cost_micros_by_currency=None)
        last = dict(page, turns=[dict(turn_id='2')], next_cursor=None)
        client.rpc.side_effect = [page, RuntimeError('query.sessions: usage_snapshot_changed: retry'), page, last]
        self.assertEqual(usage_snapshot(client, 'root'), [page, last])
        for final in [dict(last, turns=page['turns']), dict(last, cost_micros_by_currency={}),
                      dict(last, page_totals=dict(part, unknown_cost_turns=0))]:
            client.rpc.side_effect = [page, final]
            with self.assertRaises(ValueError):
                usage_snapshot(client, 'root')


if __name__ == '__main__':
    unittest.main()
