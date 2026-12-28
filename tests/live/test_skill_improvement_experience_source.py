"""The Skill trial must use its exact completed discussion as feedback evidence."""
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import p5b_skill_improvement as trial


class DelayedExperienceClient:
    def __init__(self, publish_completed=True):
        self.publish_completed = publish_completed
        self.directory_reads = 0
        self.feedback_inputs = []

    def rpc(self, method, params=None):
        if method == 'query.workspace':
            return {'active_project': {'id': 'project', 'revision': 7}}
        if method == 'query.session':
            return {'session': {'revision': 8}, 'turns': [{'id': 'discussion-turn', 'status': 'completed'}]}
        if method == 'query.role_experience':
            self.directory_reads += 1
            rows = [
                {'session_id': 'discussion-session', 'turn_id': 'discussion-turn', 'kind': 'conversation_input', 'project_id': 'project', 'snapshot_id': 'inherited-input'},
                {'session_id': 'discussion-session', 'turn_id': 'different-turn', 'kind': 'conversation_completed', 'project_id': 'project', 'snapshot_id': 'other-completed-turn'},
            ]
            if self.publish_completed and self.directory_reads >= 2:
                rows.append({'session_id': 'discussion-session', 'turn_id': 'discussion-turn', 'kind': 'conversation_completed', 'project_id': 'project', 'snapshot_id': 'exact-completed-discussion'})
            return {'records': rows}
        raise AssertionError(method)

    def command(self, method, target=None, revision=None, payload=None):
        if method == 'session.open':
            return {'id': 'discussion-session'}
        if method == 'conversation.send':
            if payload.get('workflow_improvement'):
                self.feedback_inputs.append(payload)
                return {'id': 'feedback-turn', 'workflow_improvement_id': 'request-from-exact-source'}
            return {'id': 'discussion-turn'}
        raise AssertionError(method)

    def wait(self, read, predicate, timeout=300):
        for _ in range(4):
            value = read()
            if predicate(value):
                return value
        raise TimeoutError('The exact completed experience was never projected')


class SkillImprovementExperienceSource(unittest.TestCase):
    def discuss(self, client, output):
        context = {'project': 'project', 'commit': 'frozen-commit'}
        accepted = {'policy': {'evaluation': {}}, 'candidate_agent_ref': 'real-first-agent:1', 'candidate_ref': 'real-first-skill:1'}
        with patch.object(trial, 'configure', return_value={'policy': 'frozen'}), patch.object(trial, 'verify_request', return_value={'outcome': 'accepted'}):
            return trial.discuss(client, context, accepted, output)

    def test_projection_lag_never_substitutes_input_or_another_completed_turn(self):
        client = DelayedExperienceClient()
        with tempfile.TemporaryDirectory() as directory:
            self.discuss(client, Path(directory))
        self.assertEqual(client.feedback_inputs[0]['experience_refs'], [{'source_project_id': 'project', 'snapshot_id': 'exact-completed-discussion'}])
        self.assertEqual(client.directory_reads, 2)

    def test_missing_completed_source_never_admits_an_improvement(self):
        client = DelayedExperienceClient(publish_completed=False)
        with tempfile.TemporaryDirectory() as directory:
            with self.assertRaises(TimeoutError):
                self.discuss(client, Path(directory))
        self.assertEqual(client.feedback_inputs, [])


if __name__ == '__main__':
    unittest.main()
