import unittest
from first_use import digest

from learning_cohort import compare, lineage, package_adoption


def admissions():
    cases = [{'class': k, 'baseline': {'attempts': 3, 'successes': 0 if k == 'original' else 3}, 'candidate': {'attempts': 3, 'successes': 3}}
             for k in ('original', 'holdout', 'holdout', 'retained', 'retained')]
    samples = [{'run_id': f'trial-{i}'} for i in range(30)]

    def actor(who):
        return dict(agent_revision_id=who, session_id=who + '-s', turn_id=who + '-t',
                    model_identity={'family': who}, read_only=True)

    record = dict(origin={'instance_id': 'original', 'failure': 'mismatch'}, status='finished', outcome='accepted',
                  proposal_execution_id='proposal', proposal_output=actor('proposer'), candidate_digest='hash',
                  independent_review=dict(run_id='review', output=actor('reviewer'), receipt=dict(approve=True,
                                          request_id='request', candidate_digest='hash', evidence_digest='proof')),
                  policy=dict(proposer_ref='proposer', evaluation={'reviewer_ref': 'reviewer'},
                              verification_cases=[{'inputs': {'i': i}} for i in range(5)]),
                  evaluation_report=dict(cases=cases, decision='eligible', tokens=12, interventions=0),
                  baseline_verification=samples[:15], verification=samples[15:],
                  adoption=dict(request_id='request', candidate_digest='hash', selection_id='b',
                                previous_selection_id='a', workflow_ref='v2', previous_workflow_ref='v1'),
                  candidate_ref='v2', use_receipt=dict(run_id='use', plan_revision_id='plan', workflow_ref='v2'),
                  feedback_execution_id='feedback', feedback_output=dict(output_id='receipt', agent_revision_id='manager'))
    return {'id': 'request', 'data': record}


def group():
    cases = [dict(inputs_digest=f'i{i}', environment_digest='e', criteria='published') for i in range(10)]
    return dict(kind='workflow', cases=cases, repetitions=3, currency='USD', max_micros=60, assessor='blind')


def experiment():
    observations = []
    actual = {}
    for i in range(60):
        key = f'work-{i}'
        old = (i // 2 + i) % 2 == 0
        actual[key] = dict(started=i, subject='v1' if old else 'v2', inputs_digest=f'i{i // 6}',
                           environment_digest='e', cost=1, currency='USD', completed=True)
        observations.append(dict(ordinal=i, run_id=key, passed=not old, critical=False, interventions=0,
                                 assessor='blind', evidence='receipt', criteria='published'))
    return observations, actual


class LearningCohort(unittest.TestCase):
    def test_adoption_must_be_used_and_not_rolled_back(self):
        request = admissions()
        self.assertEqual(lineage(request, 'workflow')['subjects'], ['v1', 'v2'])
        with self.assertRaisesRegex(ValueError, 'reverted'):
            lineage({**request, 'rollback': {'selection_id': 'v3'}}, 'workflow')
        request['data']['use_receipt']['run_id'] = 'trial-9'
        with self.assertRaisesRegex(ValueError, 'reused execution'):
            lineage(request, 'workflow')

    def test_later_tasks_cannot_reuse_trial_ids_or_change_budget(self):
        chain = lineage(admissions(), 'workflow')
        obs, runs = experiment()

        def run():
            return compare(group(), chain, obs, runs.get, set(chain['excluded_runs']))
        self.assertTrue(run()['passed'])
        runs['work-1']['cost'] = 2
        self.assertFalse(run()['passed'])
        runs['work-1']['cost'] = None
        with self.assertRaisesRegex(ValueError, 'missing'):
            run()
        obs[1]['run_id'] = 'trial-9'
        with self.assertRaisesRegex(ValueError, 'replayed'):
            run()

    def test_one_task_votes_once_and_critical_retry_blocks(self):
        chain = lineage(admissions(), 'workflow')
        obs, runs = experiment()
        obs[1]['passed'] = obs[2]['passed'] = False
        self.assertTrue(compare(group(), chain, obs, runs.get, set())['passed'])
        obs[1]['critical'] = True
        self.assertFalse(compare(group(), chain, obs, runs.get, set())['passed'])

    def test_project_nonzero_baseline_and_reduction(self):
        obs, runs = experiment()
        rule = {**group(), 'kind': 'team', 'metric': 'interventions'}
        chain = lineage(admissions(), 'workflow')
        self.assertFalse(compare(rule, chain, obs, runs.get, set())['passed'])
        obs[0]['interventions'], obs[1]['interventions'] = 5, 4
        self.assertTrue(compare(rule, chain, obs, runs.get, set())['passed'])
        obs[1]['interventions'] = 5
        self.assertFalse(compare(rule, chain, obs, runs.get, set())['passed'])

    def test_package_rollback_even_with_equal_content_is_not_adoption(self):
        pinned = {'id': 'adopted', 'hash': 'h'}
        receipt = {'preview': dict(action='adopt', project_id='p', package_digest='pinned', selection_id='before',
                                   authoring={'model_sha256': 'm'}), 'applied': pinned}
        receipt['preview']['role_agent_bindings'] = {'role': 'agent'}
        receipt['preview_digest'] = digest(receipt['preview'])
        current = dict(id='adopted', content_hash='h', supersedes='before',
                       data={'role_agent_bindings': {'role': 'agent'}})
        package_adoption('p', pinned, receipt, current)
        with self.assertRaisesRegex(ValueError, 'rolled back'):
            package_adoption('p', pinned, receipt, {**current, 'id': 'other'})
