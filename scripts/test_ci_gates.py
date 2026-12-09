"""Regression tests for CI selection and release authorization."""
import importlib.util
import pathlib
import json
import os
import subprocess
import sys
import textwrap
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]


def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts' / f'{name}.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class SelectionTests(unittest.TestCase):
    def test_only_known_documentation_skips_compilation(self):
        select = load('ci_plan').needs_code_checks
        self.assertFalse(select(['README.md', 'docs/RELEASING.md', 'website/index.html']))
        for path in ['src/main.rs', 'ui/icons/app.ico', 'Cargo.lock', '.github/workflows/ci.yml',
                     'scripts/install.sh', 'new-build-input', 'docs/GETTING-STARTED.md',
                     'website/guide.html']:
            with self.subTest(path=path):
                self.assertTrue(select(['README.md', path]))
        self.assertTrue(select([]))

    def test_renames_select_both_old_and_new_paths(self):
        module = load('ci_plan')
        from unittest.mock import patch
        with patch.object(module.subprocess, 'check_output', return_value=b'src/old.rs\0docs/old.md\0') as git:
            self.assertTrue(module.needs_code_checks(module.changed_paths('a' * 40)))
        self.assertIn('--no-renames', git.call_args.args[0])
        self.assertIn('-z', git.call_args.args[0])


class ReleaseCiTests(unittest.TestCase):
    def setUp(self):
        self.module = load('check_release_ci')
        self.sha = 'a' * 40
        self.run = dict(id=123, head_sha=self.sha, head_branch='main', event='push',
                        path='.github/workflows/ci.yml', status='completed', conclusion='success')

    def test_only_matching_main_push_can_authorize_release(self):
        for change in [dict(head_sha='b' * 40), dict(head_branch='feature'),
                       dict(event='pull_request'), dict(path='.github/workflows/other.yml')]:
            with self.subTest(change=change):
                with self.assertRaises(ValueError):
                    self.module.ci_state([self.run | change], self.sha)
        self.assertEqual(self.module.ci_state([self.run], self.sha), 'success')

    def test_failed_cancelled_or_skipped_ci_blocks_release(self):
        for conclusion in ['failure', 'cancelled', 'skipped', 'timed_out', 'neutral', None]:
            with self.subTest(conclusion=conclusion):
                with self.assertRaises(ValueError):
                    self.module.ci_state([self.run | dict(conclusion=conclusion)], self.sha)

    def test_pending_ci_waits_and_latest_run_supersedes_old_success(self):
        self.assertEqual(self.module.ci_state([], self.sha), 'pending')
        self.assertEqual(self.module.ci_state([self.run | dict(status='in_progress')], self.sha), 'pending')
        with self.assertRaises(ValueError):
            self.module.ci_state([self.run | dict(id=124, conclusion='failure'), self.run], self.sha)

    def test_polling_queries_exact_sha_and_times_out_without_success(self):
        from unittest.mock import patch
        with patch.object(self.module, 'fetch_runs', return_value=[]) as fetch, \
             patch.object(self.module.time, 'monotonic', side_effect=[0, 2]):
            with self.assertRaises(TimeoutError):
                self.module.wait_for_ci('owner/repo', self.sha, timeout=1)
        fetch.assert_called_once_with('owner/repo', self.sha)

    def test_polling_accepts_success_after_pending(self):
        from unittest.mock import patch
        with patch.object(self.module, 'fetch_runs', side_effect=[[], [self.run]]), \
             patch.object(self.module.time, 'sleep'):
            self.module.wait_for_ci('owner/repo', self.sha, timeout=30)


class AggregateTests(unittest.TestCase):
    def run_gate(self, code, **changes):
        workflow = (ROOT / '.github/workflows/ci.yml').read_text(encoding='utf-8')
        script = workflow.split("python3 - <<'PY'\n", 1)[1].split('          PY', 1)[0]
        jobs = {name: {'result': 'success'} for name in ['plan', 'format', 'deny']}
        jobs['plan']['outputs'] = {'code': code}
        for name in ['test', 'macos-intel', 'ui', 'ui-macos', 'ui-linux', 'installer', 'install-script']:
            jobs[name] = {'result': 'success' if code == 'true' else 'skipped'}
        for name, result in changes.items():
            jobs[name]['result'] = result
        return subprocess.run([sys.executable, '-c', textwrap.dedent(script)],
                              env=dict(os.environ, RESULTS=json.dumps(jobs)),
                              capture_output=True, timeout=10).returncode

    def test_code_and_documentation_plans_pass(self):
        self.assertEqual(self.run_gate('true'), 0)
        self.assertEqual(self.run_gate('false'), 0)

    def test_failed_cancelled_or_skipped_required_jobs_fail(self):
        for result in ['failure', 'cancelled', 'skipped']:
            with self.subTest(result=result):
                self.assertNotEqual(self.run_gate('true', test=result), 0)
        self.assertNotEqual(self.run_gate('false', deny='failure'), 0)
        self.assertNotEqual(self.run_gate('false', plan='failure'), 0)
        self.assertNotEqual(self.run_gate(''), 0)


if __name__ == '__main__':
    unittest.main()
