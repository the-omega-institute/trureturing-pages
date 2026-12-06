import base64
import copy
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

from lib import sync_observation as sync
from lib.reconcile_releases import REPOSITORY

A, B = 'a' * 40, 'b' * 40
NOW = '2026-10-02T07:00:00Z'


class NativeObservationAdapterTests(unittest.TestCase):
    def test_read_delegates_to_rust_with_credentials_in_stdin(self):
        from lib.native_observation_read import ObservationReader
        with patch('lib.native_observation_read.subprocess.run', return_value=Mock(
                returncode=0, stdout='{"status":200,"value":{"sha":"bound"}}')) as run, \
             patch.dict('os.environ', {'GH_TOKEN': 'private-token'}):
            self.assertEqual(ObservationReader('owner/pages').get_json('contents/diagnostic'), {'sha': 'bound'})
        command = run.call_args.args[0]
        self.assertIn('pages-observation-read', command)
        self.assertNotIn('private-token', command)
        request = json.loads(run.call_args.kwargs['input'])
        self.assertEqual(request, {'repository': 'owner/pages', 'path': 'contents/diagnostic', 'token': 'private-token'})

    def test_only_explicit_not_found_can_create_missing_diagnostic_state(self):
        from lib.native_observation_read import ObservationReader
        from urllib.error import HTTPError
        with patch('lib.native_observation_read.subprocess.run', return_value=Mock(
                returncode=0, stdout='{"status":404}')):
            with self.assertRaises(HTTPError) as failure:
                ObservationReader('owner/pages').get_json('contents/diagnostic')
            self.assertEqual(failure.exception.code, 404)
        with patch('lib.native_observation_read.subprocess.run', return_value=Mock(
                returncode=1, stderr='observation HTTP 504')):
            with self.assertRaisesRegex(ValueError, '504'):
                ObservationReader('owner/pages').get_json('contents/diagnostic')


class Client:
    def get_json(self, path):
        if path.startswith('compare/'):
            return {'status': 'ahead', 'merge_base_commit': {'sha': A}, 'behind_by': 0, 'ahead_by': 420}
        if path == 'actions/workflows/ci-current.yml':
            return {'id': 7, 'path': '.github/workflows/ci-current.yml', 'state': 'active'}
        if path.startswith('actions/workflows/ci-current.yml/runs?'):
            return {'workflow_runs': [{'id': 42, 'workflow_id': 7, 'path': '.github/workflows/ci-current.yml',
                    'head_sha': B, 'head_branch': 'dev', 'event': 'push',
                    'head_repository': {'full_name': REPOSITORY}, 'status': 'in_progress', 'conclusion': None}]}
        if path.startswith('actions/workflows/sync-upstream.yml/runs?'):
            return {'workflow_runs': [{'id': 52, 'path': '.github/workflows/sync-upstream.yml',
                    'head_branch': 'dev', 'status': 'completed', 'conclusion': 'failure'}]}
        raise AssertionError(path)


class SourceObservationTests(unittest.TestCase):
    def test_source_lag_and_failed_publisher_remain_visible_when_release_lag_is_zero(self):
        value = sync.observe(Client(), Client(), A, B, NOW)
        self.assertEqual(value['state'], 'fresh')
        self.assertEqual(value['commits_ahead'], 420)
        self.assertEqual(value['reason'], 'publication-failed')
        self.assertEqual(value['ci_status'], 'in_progress')
        self.assertEqual(value['publication_run_id'], 52)

    def test_deleted_workflow_is_a_diagnostic_not_a_healthy_empty_queue(self):
        client = Client()
        original = client.get_json
        client.get_json = lambda p: {'path': '.github/workflows/ci-current.yml', 'state': 'deleted'} if p == 'actions/workflows/ci-current.yml' else original(p)
        value = sync.observe(client, Client(), A, B, NOW)
        self.assertEqual(value['reason'], 'ci-workflow-unavailable')
        self.assertIsNone(value['ci_run_id'])

    def test_diverged_source_distance_is_unknown(self):
        client = Client()
        original = client.get_json
        client.get_json = lambda p: {'status': 'diverged'} if p.startswith('compare/') else original(p)
        self.assertIsNone(sync.observe(client, Client(), A, B, NOW)['commits_ahead'])

    def test_unavailable_or_fork_ci_cannot_claim_fresh_source_progress(self):
        for bad in [OSError('offline'), 'fork']:
            client = Client()
            original = client.get_json
            def get(path):
                if isinstance(bad, OSError):
                    raise bad
                value = original(path)
                if path.startswith('actions/workflows/ci-current.yml/runs?'):
                    value['workflow_runs'][0]['head_repository']['full_name'] = 'fork/repo'
                return value
            client.get_json = get
            value = sync.observe(client, Client(), A, B, NOW)
            self.assertEqual(value['state'], 'unavailable')
            self.assertEqual(value['reason'], 'source-observation-failed')

    def test_unserved_candidate_is_never_written_to_diagnostic_branch(self):
        from tests.test_version_status import VersionStatusTests
        case = VersionStatusTests(); case.setUp()
        value = case.build(for_deployment=True)
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / 'status.json'; path.write_text(json.dumps(value))
            with patch.object(sync.subprocess, 'run') as execute:
                with self.assertRaisesRegex(ValueError, 'unserved'):
                    sync.publish('owner/pages', path, A)
                execute.assert_not_called()

    def test_observation_write_updates_only_json_and_preserves_newer_snapshot(self):
        from tests.test_version_status import VersionStatusTests
        case = VersionStatusTests(); case.setUp()
        value = case.build()
        client = sync.reconcile.GitHub('owner/pages')
        old = copy.deepcopy(value)
        previous = {'sha': B, 'content': base64.b64encode(json.dumps(old).encode()).decode()}
        client.get_json = lambda path: {'ref': 'refs/heads/' + sync.BRANCH} if path.startswith('git/') else previous
        with tempfile.TemporaryDirectory() as temp:
            source = Path(temp) / 'status.json'; source.write_text(json.dumps(value))
            with patch.object(sync, 'ObservationReader', return_value=client), \
                 patch.object(sync.subprocess, 'run', return_value=type('Result', (), {'stdout': '{}'})()) as execute:
                sync.publish('owner/pages', source, A)
                self.assertEqual(execute.call_count, 1)
                call = execute.call_args
                self.assertEqual(call.args[0], ['gh', 'api', '--method', 'PUT', 'repos/owner/pages/contents/' + sync.PATH, '--input', '-'])
                payload = json.loads(call.kwargs['input'])
                self.assertEqual(payload['branch'], sync.BRANCH)
                self.assertEqual(payload['sha'], B)
                self.assertEqual(json.loads(base64.b64decode(payload['content'])), value)
            old['observation']['checked_at'] = '2099-01-01T00:00:00Z'
            previous['content'] = base64.b64encode(json.dumps(old).encode()).decode()
            with patch.object(sync, 'ObservationReader', return_value=client), patch.object(sync.subprocess, 'run') as execute:
                with self.assertRaisesRegex(ValueError, 'newer observation'):
                    sync.publish('owner/pages', source, A)
                execute.assert_not_called()


    def test_successful_wait_and_rejection_remain_blocked_semantically(self):
        from lib.upstream_publication import OUTCOME_SCHEMA
        for status, reason in [('awaiting-scribe-publication','awaiting-scribe-publication'),
                               ('content-validation-rejected','publication-content-rejected'),
                               ('upstream-release-unavailable','upstream-release-unavailable')]:
            pages=Client(); original=pages.get_json
            outcome={'schema':OUTCOME_SCHEMA,'source_repository':REPOSITORY,'source_commit':B,
                     'adapter_commit':A,'input_digest':'sha256:'+'d'*64,'run_id':52,
                     'status':status,'rejection_run_id':51}
            def get(path):
                if path.startswith('contents/'): return {'content':base64.b64encode(json.dumps(outcome).encode()).decode()}
                result=original(path)
                if path.startswith('actions/workflows/sync-upstream'):
                    result['workflow_runs'][0].update(conclusion='success',head_sha=A)
                return result
            pages.get_json=get
            result=sync.observe(Client(),pages,A,B,NOW)
            self.assertEqual(result['reason'],reason)
            self.assertEqual(result['publication_conclusion'],'success')
            self.assertEqual(result['publication_source_commit'],B)
            outcome['run_id']=53
            self.assertIsNone(sync.observe(Client(),pages,A,B,NOW)['reason'])

    def test_fallback_publication_does_not_hide_a_newer_native_rejection(self):
        from lib.upstream_publication import OUTCOME_SCHEMA
        from tests.test_version_status import VersionStatusTests
        from lib.version_status import validate_status
        for reason,status in [('publication-content-rejected','content-validation-rejected'),
                              ('upstream-release-unavailable','upstream-release-unavailable')]:
            outcome={'schema':OUTCOME_SCHEMA,'source_repository':REPOSITORY,'source_commit':A,
                     'adapter_commit':A,'input_digest':'sha256:'+'d'*64,'run_id':52,'status':'published',
                     'newer_rejection':{'source_commit':B,'status':status,'run_id':51,'reason':'native refusal'}}
            pages=Client();original=pages.get_json
            def get(path):
                if path.startswith('contents/'):return {'content':base64.b64encode(json.dumps(outcome).encode()).decode()}
                result=original(path)
                if path.startswith('actions/workflows/sync-upstream'):result['workflow_runs'][0].update(conclusion='success',head_sha=A)
                return result
            pages.get_json=get
            observed=sync.observe(Client(),pages,A,B,NOW)
            self.assertEqual(observed['reason'],reason)
            self.assertEqual(observed['publication_source_commit'],B)
            self.assertEqual(observed['rejection_run_id'],51)
            case=VersionStatusTests();case.setUp();value=case.build()
            value['source_observation']=observed
            validate_status(value)
            outcome['run_id']=52; outcome['adapter_commit']=B
            self.assertIsNone(sync.observe(Client(),pages,A,B,NOW)['reason'])

    def test_updated_verified_publication_still_exposes_newer_report_ci_failure(self):
        from lib.upstream_publication import OUTCOME_SCHEMA
        outcome={'schema':OUTCOME_SCHEMA,'source_repository':REPOSITORY,'source_commit':A,
                 'adapter_commit':A,'input_digest':'sha256:'+'d'*64,'run_id':52,'status':'published',
                 'report_ci':{'status':'upstream-ci-failed','source_commit':B,'ci_run_id':41,
                              'ci_status':'completed','ci_conclusion':'failure'}}
        pages=Client();original=pages.get_json
        def get(path):
            if path.startswith('contents/'):return {'content':base64.b64encode(json.dumps(outcome).encode()).decode()}
            value=original(path)
            if path.startswith('actions/workflows/sync-upstream'):value['workflow_runs'][0].update(conclusion='success',head_sha=A)
            return value
        pages.get_json=get
        value=sync.observe(Client(),pages,A,B,NOW)
        self.assertEqual(value['reason'],'upstream-ci-failed')
        self.assertEqual(value['publication_source_commit'],B)
        self.assertEqual(value['report_ci_run_id'],41)
        self.assertEqual(value['ci_status'],'in_progress')
        self.assertEqual(value['report_ci_conclusion'],'failure')
        from tests.test_version_status import VersionStatusTests
        from lib.version_status import validate_status
        case=VersionStatusTests();case.setUp();status=case.build()
        status['source_observation']=value
        validate_status(status)

    def test_newer_rejection_reason_source_and_run_remain_one_receipt(self):
        from lib.upstream_publication import OUTCOME_SCHEMA
        for old_status,new_status,reason in [
            ('content-validation-rejected','upstream-release-unavailable','upstream-release-unavailable'),
            ('upstream-release-unavailable','content-validation-rejected','publication-content-rejected')]:
            outcome={'schema':OUTCOME_SCHEMA,'source_repository':REPOSITORY,'source_commit':A,
                     'adapter_commit':A,'input_digest':'sha256:'+'d'*64,'run_id':52,'status':old_status,
                     'rejection_run_id':49,
                     'newer_rejection':{'source_commit':B,'status':new_status,'run_id':51,'reason':'native refusal'},
                     'report_ci':{'status':'upstream-ci-failed','source_commit':'c'*40,'ci_run_id':41,
                                  'ci_status':'completed','ci_conclusion':'failure'}}
            pages=Client();original=pages.get_json
            def get(path):
                if path.startswith('contents/'):return {'content':base64.b64encode(json.dumps(outcome).encode()).decode()}
                result=original(path)
                if path.startswith('actions/workflows/sync-upstream'):result['workflow_runs'][0].update(conclusion='success',head_sha=A)
                return result
            pages.get_json=get
            observed=sync.observe(Client(),pages,A,B,NOW)
            self.assertEqual(observed['reason'],reason)
            self.assertEqual(observed['publication_source_commit'],B)
            self.assertEqual(observed['rejection_run_id'],51)
            self.assertEqual(observed['report_ci_run_id'],41)

if __name__ == '__main__':
    unittest.main()
