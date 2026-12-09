"""Require the latest main-push CI run for the resolved release commit."""
import argparse
import json
import subprocess
import time
import urllib.parse


def fetch_runs(repository, sha):
    query = urllib.parse.urlencode({'head_sha': sha, 'event': 'push', 'branch': 'main', 'per_page': 100})
    result = subprocess.check_output([
        'gh', 'api', '--paginate', '--slurp',
        f'repos/{repository}/actions/workflows/ci.yml/runs?{query}',
    ], text=True, timeout=60)
    return [run for page in json.loads(result) for run in page['workflow_runs']]


def ci_state(runs, sha):
    if not runs:
        return 'pending'
    matching = [run for run in runs if run['head_sha'] == sha
                and run['head_branch'] == 'main' and run['event'] == 'push'
                and run['path'] == '.github/workflows/ci.yml']
    if not matching:
        raise ValueError('No matching main-push CI run for the verified commit')
    latest = max(matching, key=lambda run: run['id'])
    if latest['status'] != 'completed':
        return 'pending'
    if latest['conclusion'] != 'success':
        raise ValueError(f"CI run {latest['id']} concluded {latest['conclusion']}; refusing release")
    return 'success'


def wait_for_ci(repository, sha, timeout=1800):
    deadline = time.monotonic() + timeout
    while True:
        if ci_state(fetch_runs(repository, sha), sha) == 'success':
            print(f'CI passed for {sha[:12]}', flush=True)
            return
        if time.monotonic() >= deadline:
            raise TimeoutError('Timed out waiting for successful CI; rerun release after CI passes')
        print(f'Waiting for main-push CI on {sha[:12]}...', flush=True)
        time.sleep(20)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--repo', required=True)
    parser.add_argument('--sha', required=True)
    args = parser.parse_args()
    wait_for_ci(args.repo, args.sha)
