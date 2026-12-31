"""Counterexamples to false-green end-to-end acceptance; no live services."""
import gzip
import hashlib
import json
import sqlite3
import tempfile
import unittest
import zipfile
from contextlib import closing
from pathlib import Path
from uuid import uuid4

from engineering_evidence import check_publication, check_scope, value_digest
from export_evidence import feature_database, read_payload, record_reader

from verify_project_regression import (check_confirmation, check_merge, check_risks, check_signature,
                                       check_test, check_unassisted, check_work_configuration, project_selection, read_output)


class ActualExecutionTests(unittest.TestCase):
    def setUp(self):
        self.result = {
            'status': 'succeeded', 'skipped': False, 'candidate': 'tested',
            'container_id': 'actual-container', 'writer_revoked': True,
            'image_digest': 'sha256:pinned', 'expected_failure': False,
            'counts': {'tests': 2, 'passed': 2, 'failed': 0}, 'exit_code': 0,
            'execution': {'command': 'node --test suite.cjs', 'cwd': '/work',
                          'files': [{'path': 'suite.cjs', 'content': 'original'}], 'exit_code': 0},
            'report': 'original report',
            'report_sha256': hashlib.sha256(b'original report').hexdigest(),
        }

    def test_actual_execution_passes(self):
        check_test(self.result, 'tested')

    def test_successfully_skipped_node_cannot_prove_regression(self):
        self.result.update(skipped=True, counts={'tests': 0, 'passed': 0, 'failed': 0})
        with self.assertRaisesRegex(AssertionError, 'skipped'):
            check_test(self.result, 'tested')

    def test_different_candidate_cannot_reuse_green_result(self):
        with self.assertRaisesRegex(AssertionError, 'candidate mismatch'):
            check_test(self.result, 'new candidate')

    def test_missing_execution_or_stop_proof_is_rejected(self):
        for key, value in [('execution', None), ('container_id', None), ('writer_revoked', False)]:
            result = {**self.result, key: value}
            with self.subTest(key=key), self.assertRaises(AssertionError):
                check_test(result, 'tested')

    def test_empty_or_partial_test_suite_is_rejected(self):
        for counts in [{'tests': 0}, {'tests': 2, 'passed': 1, 'failed': 0, 'skipped': 1}]:
            with self.subTest(counts=counts), self.assertRaises(AssertionError):
                check_test({**self.result, 'counts': counts}, 'tested')

    def test_environment_failure_is_not_real_red(self):
        result = {**self.result, 'expected_failure': True, 'exit_code': 1,
                  'counts': {'tests': 2, 'failed': 2, 'passed': 0}, 'assertion_failed': False,
                  'execution': {**self.result['execution'], 'exit_code': 1}}
        with self.assertRaisesRegex(AssertionError, 'business assertion'):
            check_test(result, 'tested', red=True)
        result['assertion_failed'] = True
        check_test(result, 'tested', red=True)
        for changes in [{'failure_type': 'environment'}, {'counts': {**result['counts'], 'skipped': 1}},
                        {'waived': True}, {'execution': self.result['execution']}]:
            with self.subTest(changes=changes), self.assertRaises(AssertionError):
                check_test({**result, **changes}, 'tested', red=True)

    def test_modified_report_is_rejected(self):
        self.result['report'] += ' invented success'
        with self.assertRaisesRegex(AssertionError, 'digest'):
            check_test(self.result, 'tested')


class ExactDeliveryTests(unittest.TestCase):
    def test_maintenance_cannot_be_reported_as_an_unassisted_run(self):
        controller = {'id': 'manager', 'epoch': 1}
        confirm = ('workflow_decision', 'root', {'root_instance_id': 'root',
                   'actor': {'kind': 'human'}, 'operation': 'confirm'})
        check_unassisted([confirm], 'root', {'root', 'task'}, controller)
        for item in [('controller_input', 'manager', {}), ('workflow_change', 'task', {}),
                     ('workflow_decision', 'root', {**confirm[2], 'operation': 'dispatch'}),
                     ('workflow_human_decision', 'decision', {'request': {'instance_id': 'task', 'operation': 'workflow.change.apply'}})]:
            with self.subTest(item=item), self.assertRaises(AssertionError):
                check_unassisted([confirm, item], 'root', {'root', 'task'}, controller)

    def test_stale_human_signature_and_exception_are_rejected(self):
        step = {'id': 'current', 'input_digest': 'digest', 'outputs': {'result': 'output'}}
        decision = {'execution_id': 'current', 'input_digest': 'digest',
                    'outputs': {'result': 'output'}, 'actor': {'kind': 'human'}}
        check_confirmation(decision, step)
        for changed in [{'execution_id': 'old'}, {'outputs': {'result': 'old'}},
                        {'actor': {'kind': 'controller'}}, {'override_completion': True}]:
            with self.subTest(changed=changed), self.assertRaises(AssertionError):
                check_confirmation({**decision, **changed}, step)

    def test_merge_and_sync_must_both_use_tested_candidate(self):
        publication = {'revision': 'tested'}
        merged = {'publication': publication, 'revision': 'tested', 'synchronized': True,
                  'pull_request': {'merged': True, 'merge_commit': 'tested'},
                  'sync': {'revision': 'tested', 'synchronized': True}}
        check_merge(merged, publication)
        for changed in [{'publication': {'revision': 'different'}}, {'synchronized': False},
                        {'sync': {'revision': 'old', 'synchronized': True}},
                        {'pull_request': {'merged': False, 'merge_commit': None}}]:
            with self.subTest(changed=changed), self.assertRaises(AssertionError):
                check_merge({**merged, **changed}, publication)


class CurrentDeliveryTests(unittest.TestCase):
    def test_scoped_target_and_task_to_feature_binding(self):
        namespace = 'codex/teams-live-g1-a01'
        context = {'github_repo': 'xfork24/devdesk', 'mainline': namespace, 'branch_namespace': namespace,
                   'initial_sha': '1' * 40, 'project': 'project', 'root': 'root'}
        check_scope(context, 'xfork24/devdesk')
        for changed in [{'github_repo': 'other/test'}, {'mainline': 'main'}, {'branch_namespace': 'codex/other'}]:
            with self.assertRaises(AssertionError):
                check_scope({**context, **changed}, 'xfork24/devdesk')
        pr = {'repository': context['github_repo'], 'base': 'base', 'head': 'tested',
              'marker': '<!-- devdesk:project=project:merge=child -->',
              'head_branch': namespace + '-candidates/child', 'base_branch': namespace + '-features/feature'}
        publication = {'revision': 'tested', 'source_revision': 'source', 'target_revision': 'base',
                       'owner_id': 'task', 'source_branch': namespace + '-tasks/task'}
        def check(pull):
            check_publication(context, 'child', {'owner_id': 'task'}, {**publication, 'pull_request': pull}, 'feature')
        check(pr)
        check({**pr, 'head_branch': publication['source_branch'], 'head': 'source'})
        for change in [{'head': 'old'}, {'head_branch': 'devdesk/tasks/task'}, {'base_branch': namespace},
                       {'repository': 'other/test'}, {'base': 'stale'}, {'marker': 'other'}]:
            with self.subTest(change=change), self.assertRaises(AssertionError):
                check({**pr, **change})

    def test_human_binding_is_per_request_project_revision_and_principal(self):
        db = sqlite3.connect(':memory:')
        self.addCleanup(db.close)
        db.execute('CREATE TABLE governance_records(type,id,definition_id,revision,data)')
        step = {'id': 'approval', 'input_digest': 'digest', 'outputs': {'result': 'receipt'}}
        request = {'operation': 'workflow.step.confirm', 'arguments': {'execution_id': 'approval',
                   'instance_id': 'root', 'plan_revision_id': 'plan', 'input_digest': 'digest',
                   'outputs': step['outputs']}}
        signer = {'subject_id': 'reviewer', 'source': 'local_principal',
                  'grant': {'project_id': 'project', 'role': 'approver', 'version': 1}}
        requester = {'subject_id': 'requester', 'source': 'local_principal',
                     'grant': {'project_id': 'project', 'role': 'operator', 'version': 1}}
        pending = {'request': request, 'status': 'approved', 'decision_ref': 'signed',
                   'plan_revision_id': 'plan', 'actor': {'kind': 'human'}, 'operator': requester}
        common = {'operator': signer, 'reason': 'verified', 'actor': {'kind': 'human'}}
        confirmation = {**common, 'execution_id': 'approval', 'outputs': step['outputs'],
                        'input_digest': 'digest', 'request_id': 'request'}
        binding = {'request_id': 'request', 'request_revision': 7, 'request_digest': value_digest(request),
                   'project_id': 'project', 'same_subject': False, 'independent_required': True,
                   'requester': pending['operator']}
        decision = {**common, 'approved': True, 'plan_revision_id': 'plan', 'request': request, 'binding': binding}
        db.executemany('INSERT INTO governance_records VALUES(?,?,?,?,?)', [
            ('workflow_confirmation', 'confirmation', 'approval', 1, json.dumps(confirmation)),
            ('workflow_human_decision', 'signed', 'request', 1, json.dumps(decision)),
            ('workflow_pending_decision', 'request', 'root', 8, json.dumps(pending))])
        def sign():
            return check_signature(db, 'root', {'project_id': 'project'}, step, requested=True)
        self.assertEqual(sign(), confirmation)
        for change in [{'operator': {}}, {'approved': False}, {'binding': {**binding, 'request_revision': 6}},
                       {'operator': {**signer, 'grant': {**signer['grant'], 'version': True}}},
                       {'binding': {**binding, 'requester': {**requester, 'grant': {**requester['grant'], 'version': True}}}},
                       {'binding': {**binding, 'project_id': 'other'}}, {'binding': {**binding, 'same_subject': True}},
                       {'binding': {**binding, 'independent_required': 'false'}},
                       {'binding': {**binding, 'same_subject': 0}},
                       {'binding': {**binding, 'request_digest': 'stale'}}]:
            db.execute("UPDATE governance_records SET data=? WHERE id='signed'", (json.dumps({**decision, **change}),))
            with self.subTest(change=change), self.assertRaises(AssertionError):
                sign()

        def replace_operators(author, reviewer, independent, kind='human'):
            updated = {**binding, 'requester': author, 'independent_required': independent,
                       'same_subject': author == reviewer}
            for key, row in [('request', {**pending, 'operator': author, 'actor': {'kind': kind}}),
                             ('confirmation', {**confirmation, 'operator': reviewer}),
                             ('signed', {**decision, 'operator': reviewer, 'binding': updated})]:
                db.execute("UPDATE governance_records SET data=? WHERE id=?", (json.dumps(row), key))

        personal = {'source': 'local_bootstrap', 'subject_id': 'local-owner'}
        replace_operators(None, personal, False, 'controller')
        self.assertEqual(sign()['operator'], personal)
        replace_operators(None, signer, True, 'controller')
        self.assertEqual(sign()['operator'], signer)
        replace_operators(personal, personal, False)
        self.assertEqual(sign()['operator'], personal)
        for author, reviewer in [
            (requester, {**signer, 'source': 'configured_token'}),
            (requester, {**signer, 'source': 'unknown'}),
            (requester, {**signer, 'grant': {**signer['grant'], 'version': True}}),
            (requester, {**signer, 'subject_id': requester['subject_id']}),
            ({**requester, 'source': 'local_bootstrap'}, signer),
            (None, signer),
        ]:
            replace_operators(author, reviewer, True)
            with self.subTest(author=author, reviewer=reviewer), self.assertRaises(AssertionError):
                sign()

    def test_blocking_advice_and_partial_or_replayed_risk_signatures(self):
        publication = {'revision': 'tested'}
        opinion = {'recommendation': 'needs_attention', 'open_issues': ['x', 'y']}
        signed = [{'issue': risk, 'decision': 'accept_risk', 'reason': 'reviewed', 'candidate': 'tested'}
                  for risk in opinion['open_issues']]
        def check(items):
            packet = {'publication': publication, 'product_acceptance': opinion, 'review': 1,
                      'source_regression': 2, 'merge_regression': 3}
            check_risks({'reason': 'reviewed', 'acknowledgements': items}, packet, publication, 2, 3, opinion, 1)
        check(signed)
        for items in [[], signed[:1], signed[::-1], [{**signed[0], 'candidate': 'old'}, signed[1]]]:
            with self.assertRaises(AssertionError):
                check(items)
        opinion['recommendation'] = 'hold'
        with self.assertRaises(AssertionError):
            check(signed)

    def test_cut_feature_uses_verified_pack_and_content_digest(self):
        with tempfile.TemporaryDirectory() as tmp, closing(sqlite3.connect(':memory:')) as hot:
            directory = Path(tmp)
            feature = str(uuid4())
            hot.executescript('CREATE TABLE feature_cuts(feature_id); CREATE TABLE feature_archives(feature_id,digest);'
                              'CREATE TABLE payload_pack_objects(pack,offset,bytes,sha256);'
                              'CREATE TABLE feature_pack_objects(feature_id,sha256);')
            with self.assertRaisesRegex(ValueError, 'Missing sealed'):
                with feature_database(hot, directory, feature, require_pack=True):
                    pass
            body = b'{"approved":true}'
            sha = hashlib.sha256(body).hexdigest()
            (directory / 'workflows').mkdir()
            pack = directory / 'workflows' / (feature + '.pack')
            raw = directory / 'frozen.sqlite3'
            history = json.dumps([{'table': 'governance_records', 'id': 'original',
                                   'body': json.dumps({'value': {'approved': True}})}]).encode()
            block = hashlib.sha256(history).hexdigest()
            with closing(sqlite3.connect(raw)) as sealed:
                sealed.executescript('CREATE TABLE governance_records(type,id,data); CREATE TABLE history_blocks(id,digest,bytes);')
                sealed.execute('INSERT INTO history_blocks VALUES (1,?,?)', (block, len(history)))
                for identity in ('original', 'fake'):
                    sealed.execute("INSERT INTO governance_records VALUES ('workflow_output',?,?)",
                                   (identity, json.dumps({'$devdesk_history_v1': '\x1dh:0:1:0'})))
                sealed.commit()
            with zipfile.ZipFile(pack, 'w') as archive:
                archive.write(raw, 'feature.sqlite3')
                archive.writestr('objects/' + sha, body)
                archive.writestr('history/' + block + '.json.gz', gzip.compress(history))
            hot.execute('INSERT INTO feature_cuts VALUES(?)', (feature,))
            hot.execute('INSERT INTO feature_archives VALUES(?,?)', (feature, hashlib.sha256(pack.read_bytes()).hexdigest()))
            hot.execute('INSERT INTO feature_pack_objects VALUES(?,?)', (feature, sha))
            with feature_database(hot, directory, feature, require_pack=True) as db:
                read = record_reader(db, directory, feature)
                self.assertEqual(read('workflow_output', 'original'), {'value': {'approved': True}})
                with self.assertRaisesRegex(ValueError, 'history record'):
                    read('workflow_output', 'fake')
                ref = {'$devdesk_project_payload_v1': {'sha256': sha, 'bytes': len(body)}}
                self.assertEqual(read_payload(hot, db, directory, ref), {'approved': True})
                ref['$devdesk_project_payload_v1']['bytes'] -= 1
                with self.assertRaisesRegex(ValueError, 'corrupt'):
                    read_payload(hot, db, directory, ref)
            legacy = directory / 'features' / pack.name
            legacy.parent.mkdir()
            pack.rename(legacy)
            with self.assertRaises(FileNotFoundError):
                with feature_database(hot, directory, feature, require_pack=True):
                    pass
            pack.write_bytes(b'changed')
            with self.assertRaisesRegex(ValueError, 'digest'):
                with feature_database(hot, directory, feature):
                    pass


class FrozenSelectionTests(unittest.TestCase):
    def setUp(self):
        self.db = sqlite3.connect(':memory:')
        self.addCleanup(self.db.close)
        self.db.executescript("""
            CREATE TABLE source_definitions(reference,identity,type,scope,refs,data);
            CREATE TABLE governance_records(id,type,owner_project,scope,definition_id,immutable,version,refs,content_hash,data);
        """)
        self.config = dict(workflow_ref='feature-flow', standard_ref='standard', orchestration={'mode': 'agent-workflow'},
                           role_agent_bindings={'r': 'agent', 'r2': 'agent'}, test_configuration={'regression': {}},
                           harness_permission_ref='harness', sandbox_ref='container', sandbox_permission_ref='sandbox')
        self.context = dict(self.config, configuration_id='project:9', project='project', feature='feature', mode='agent-workflow')
        for kind, ref, data in [('project_configuration', 'project:9', self.config),
                                ('standard', 'standard', {}), ('sandbox', 'container', {}),
                                ('role', 'r', {}), ('role', 'r2', {}), ('agent', 'agent', {}),
                                ('permission_profile', 'sandbox', {'target_kind': 'sandbox'}),
                                ('permission_profile', 'harness', {'target_kind': 'harness'})]:
            refs = {'root_workflow_refs': ['feature-flow', 'task-flow']} if kind == 'standard' else {}
            self.db.execute('INSERT INTO source_definitions VALUES(?,?,?,?,?,?)',
                            (ref, ref.split(':')[0], kind, '"project:project"', json.dumps(refs), json.dumps(data)))
        self.read = record_reader(self.db, Path(), 'feature')
        self.feature = 'work-configuration.feature:3'

    def check(self, owner='feature', *, context=None, item_changes=None, call_changes=None, plan_changes=None,
              metadata=None, **changes):
        context = context or self.context
        automatic = context['mode']=='agent-auto'
        suffix = '.execution.run' if automatic else ''
        ref = f'work-configuration.{owner}{suffix}:3'
        work = {'kind': 'entity', 'project': 'project', 'id': owner}
        flow = owner + '-flow'
        data = dict(self.config, work=work, workflow_ref=flow, base_workflow_ref=flow,
                    source_configuration_ref='project:9' if owner == 'feature' else self.feature)
        data.update(changes)
        self.db.execute('DELETE FROM governance_records')
        self.db.execute("INSERT INTO governance_records VALUES(?,'work_configuration','project',?,?,1,3,'{}',?,?)",
                        (ref, '"project:project"', owner, value_digest([{}, data]), json.dumps(data)))
        if metadata:
            self.db.execute(f'UPDATE governance_records SET {metadata}')
        binding = dict(work_configuration_ref=ref, workflow_ref=flow, standard_ref='standard')
        plan = dict(binding, base_workflow_ref=flow, project_id='project', role_agent_bindings={'r': 'agent'},
                    harness_permission_ref='harness', sandbox_ref='container',
                    execution_selection={'sandbox_ref': 'container',
                                         'harness': {'mode': 'profile', 'permission_revision_id': 'harness'},
                                         'sandbox': {'mode': 'profile', 'permission_revision_id': 'sandbox'}})
        if automatic:
            admission = dict(configuration_ref=ref, request=dict(instance_id='run', workflow_ref=flow,
                             role_agent_bindings=self.config['role_agent_bindings']))
            self.db.execute("INSERT INTO governance_records(id,type,data) VALUES(?,?,?)",
                            ('workflow-plan-admission:run', 'workflow_plan_admission', json.dumps(admission)))
            for key in ('project_id', 'workflow_ref', 'sandbox_ref', 'role_agent_bindings'):
                plan.pop(key)
            plan.update(document_override=True, workflow_revision_id=flow, roles={'r':{'role_ref':'r'}},
                        definitions={'agent':{}})
        plan.update(plan_changes or {})
        frozen = dict(binding, instance_id='run', plan=plan, owner_id=owner, role_agent_bindings=self.config['role_agent_bindings'])
        parent = None
        if owner != 'feature':
            item = dict(id=owner, work_ref=work, relations={'feature': ['feature']})
            item.update(item_changes or {})
            inputs = {'item': item}
            call = dict(binding, owner_id=owner, member_identity=owner, input_digest=value_digest(inputs))
            call.update(call_changes or {})
            parent = self.feature, call, inputs
        check_work_configuration(self.db, self.read, context, project_selection(self.db, context), frozen, parent)

    def test_execution_only_configuration_must_match_the_admitted_root(self):
        self.config['orchestration'] = {'mode': 'agent-auto'}
        self.context.update(mode='agent-auto',root='run',orchestration=self.config['orchestration'])
        self.db.execute("UPDATE source_definitions SET data=? WHERE type='project_configuration'",(json.dumps(self.config),))
        self.check(execution_only=True)
        for drift in [{'workflow_revision_id':'other'}, {'roles':{}}, {'definitions':{}}, {'document_override':False}]:
            with self.subTest(drift=drift), self.assertRaises(AssertionError):
                self.check(execution_only=True,plan_changes=drift)
        with self.assertRaises(AssertionError):
            self.check(execution_only=False)
        with self.assertRaises(AssertionError):
            self.check(execution_only=True, context=dict(self.context,root='another-run'))

    def test_project_and_work_revisions_are_distinct_and_roles_may_be_a_subset(self):
        self.check()
        self.check('task')
        for metadata in ("immutable=0", "owner_project='other'", "definition_id='other'", "version=9",
                         "content_hash='changed'", "scope='\"project:other\"'"):
            with self.subTest(metadata=metadata), self.assertRaises(AssertionError):
                self.check(metadata=metadata)

    def test_only_the_pinned_project_source_can_corroborate_the_context(self):
        for mutation in [dict(configuration_id=self.feature), dict(configuration_id=None),
                         dict(workflow_ref='task-flow'), dict(role_agent_bindings={'r': 'other'})]:
            with self.subTest(mutation=mutation), self.assertRaises(AssertionError):
                self.check(context={**self.context, **mutation})
        for kind in ('role', 'agent', 'permission_profile', 'sandbox', 'standard', 'project_configuration'):
            with self.subTest(kind=kind), self.assertRaisesRegex(AssertionError, 'Missing or foreign'):
                self.db.execute("UPDATE source_definitions SET scope='\"project:other\"' WHERE type=?", (kind,))
                self.check()
            self.db.execute("UPDATE source_definitions SET scope='\"project:project\"' WHERE type=?", (kind,))
        self.db.execute("DELETE FROM source_definitions WHERE type='project_configuration'")
        with self.assertRaisesRegex(AssertionError, 'Missing or foreign'):
            self.check()

    def test_task_needs_standard_entry_and_permissions_for_the_correct_target(self):
        self.db.execute("UPDATE source_definitions SET refs=? WHERE type='standard'",
                        (json.dumps({'root_workflow_refs': ['feature-flow']}),))
        with self.assertRaisesRegex(AssertionError, 'workflow or Standard'):
            self.check('task')
        self.db.execute("UPDATE source_definitions SET data=? WHERE reference='harness'",
                        (json.dumps({'target_kind': 'sandbox'}),))
        with self.assertRaisesRegex(AssertionError, 'permission target'):
            self.check()

    def test_rehashed_but_wrong_selection_and_task_inheritance_fail(self):
        for mutation in [dict(source_configuration_ref='project:8'), dict(workflow_ref='task-flow'),
                         dict(standard_ref='other'), dict(sandbox_permission_ref='other'),
                         dict(role_agent_bindings={'r': 'agent'}), dict(plan_changes={'role_agent_bindings': {'r': 'other'}}),
                         dict(work={'id': 'foreign', 'project': 'project', 'kind': 'entity'})]:
            with self.subTest(mutation=mutation), self.assertRaises(AssertionError):
                self.check(**mutation)
        for mutation in [dict(source_configuration_ref='project:9'), dict(source_configuration_ref='work-configuration.feature:2'),
                         dict(item_changes={'relations': {'feature': ['other']}}), dict(call_changes={'owner_id': 'other'}),
                         dict(call_changes={'workflow_ref': 'feature-flow'}), dict(call_changes={'input_digest': 'stale'})]:
            with self.subTest(mutation=mutation), self.assertRaises(AssertionError):
                self.check('task', **mutation)


class OutputReadTests(unittest.TestCase):
    def test_large_utf8_output_is_read_completely_and_corruption_rejected(self):
        body = '"' + '中' * 30000 + '"'
        chunks = [body[:15001], body[15001:]]
        digest = hashlib.sha256(body.encode()).hexdigest()
        class FakeClient:
            def __init__(self):
                self.index = 0
            def rpc(self, method, params):
                chunk = chunks[self.index]
                self.index += 1
                end = params['offset'] + len(chunk.encode())
                return {'outputs': [{'id': 'output', 'offset': params['offset'],
                    'next_offset': end if self.index == 1 else None, 'total_bytes': len(body.encode()),
                    'value_chunk': chunk, 'data': {'provenance': {'value_digest': digest}}}]}
        self.assertEqual(read_output(FakeClient(), 'instance', 'output')['value'], '中' * 30000)
        chunks[1] = chunks[1].replace('中', '错', 1)
        with self.assertRaisesRegex(AssertionError, 'Incomplete output'):
            read_output(FakeClient(), 'instance', 'output')


if __name__ == '__main__':
    unittest.main()
