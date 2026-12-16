"""Workflow prerequisites and release package regressions."""
import os
import pathlib
import shutil
import subprocess
import tempfile
import textwrap
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
TARGETS = [
    'x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc',
    'x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu',
    'x86_64-apple-darwin', 'aarch64-apple-darwin',
]
BASH = shutil.which('bash')
if os.name == 'nt' and shutil.which('git'):
    git_bash = pathlib.Path(shutil.which('git')).resolve().parents[1] / 'usr/bin/bash.exe'
    if git_bash.is_file():
        BASH = str(git_bash)


def release_build_job():
    workflow = (ROOT / '.github/workflows/release.yml').read_text(encoding='utf-8')
    return workflow.split('  build:\n', 1)[1].split('\n  installer:\n', 1)[0]


def release_step(name):
    job = release_build_job()
    marker = f'      - name: {name}\n'
    if marker not in job:
        raise AssertionError(f'Release workflow is missing step: {name}')
    return job.split(marker, 1)[1].split('\n      - ', 1)[0]


class WorkflowTests(unittest.TestCase):
    def test_ci_macos_jobs_use_the_stable_intel_pool(self):
        # GitHub's standard arm64 macOS pool (macos-26/macos-15/macos-latest)
        # cancels queued jobs it cannot acquire within 15 minutes during the
        # November 2026 capacity shortage. Routine macOS coverage uses the
        # Intel pool (`macos-15-intel`) instead; the release build still tests
        # both macOS architectures natively (with cross-compile recovery).
        workflow = (ROOT / '.github/workflows/ci.yml').read_text(encoding='utf-8')
        self.assertNotIn('macos-26', workflow)
        self.assertNotIn('macos-15,', workflow)
        self.assertIn('os: [ubuntu-latest, windows-latest, macos-15-intel]', workflow)
        # One routine macOS job at most: every additional macOS job queues
        # for the same pool and can leave the whole run cancelled.
        # The macOS test-matrix leg carries backend tests and the
        # mixed-compiler compile; the UI runs on Windows/Linux CI and on
        # every release platform.
        self.assertEqual(workflow.count('runs-on: macos-15-intel'), 0)
        self.assertNotIn('  ui-macos:', workflow)
        self.assertNotIn('  macos-intel:', workflow)

    def test_installer_waits_for_authenticated_readiness_before_reinstall(self):
        # Holding node.lock is not readiness: the node owns the lock while
        # its listener bind and cold toolchain scan are still running, and
        # the reinstall must be exercised over a node answering status.
        script = (ROOT / 'scripts/test-installer.ps1').read_text(encoding='utf-8')
        self.assertIn('function Test-NodeReady', script)
        self.assertGreaterEqual(
            script.count("Wait-ForCondition { Test-NodeReady } 150"), 2)

    def test_release_intel_cross_compile_recovery(self):
        workflow = (ROOT / '.github/workflows/release.yml').read_text(encoding='utf-8')
        self.assertIn('macos_intel_cross_compile:', workflow)
        self.assertIn(
            "inputs.macos_intel_cross_compile && 'macos-15' || 'macos-15-intel'",
            workflow,
        )
        prep = release_step('Prepare optional macOS cross build')
        self.assertIn(
            "matrix.target == 'x86_64-apple-darwin' && runner.arch == 'ARM64'",
            prep,
        )
        self.assertIn(
            "matrix.target == 'aarch64-apple-darwin' && runner.arch == 'X64'",
            prep,
        )
        draft = workflow.split('  draft:\n', 1)[1]
        self.assertIn('MACOS_INTEL_CROSS_COMPILE:', draft)
        self.assertIn('cross-compiled on ARM macOS', draft)

    def test_ci_runs_windows_executable_integration_test(self):
        workflow = (ROOT / '.github/workflows/ci.yml').read_text(encoding='utf-8')
        self.assertIn('cargo test -p crabfarm-ui --locked', workflow)

    def test_ci_checks_linux_ui_before_release(self):
        workflow = (ROOT / '.github/workflows/ci.yml').read_text(encoding='utf-8')
        self.assertIn('  ui-linux:', workflow)

    def test_release_requires_ci_for_resolved_tag_commit(self):
        workflow = (ROOT / '.github/workflows/release.yml').read_text(encoding='utf-8')
        verify = workflow.split('  verify:\n', 1)[1].split('\n  build:\n', 1)[0]
        self.assertIn('python3 scripts/check_release_ci.py', verify)
        self.assertIn('VERIFIED_SHA: ${{ steps.resolve.outputs.sha }}', verify)
        self.assertIn('actions: read', verify)

    def test_ui_installs_wrapper_before_cargo_probes(self):
        workflow = (ROOT / '.github/workflows/ci.yml').read_text(encoding='utf-8')
        ui = workflow.split('  ui:\n', 1)[1].split('  installer:\n', 1)[0]
        self.assertLess(ui.index('uses: mozilla-actions/sccache-action@'),
                        ui.index('run: cargo fetch --locked'))

    def test_linux_ui_checks_compile_and_run_status_notifier_tests(self):
        workflow = (ROOT / '.github/workflows/ci.yml').read_text(encoding='utf-8')
        self.assertIn('  ui-linux:\n', workflow)
        job = workflow.split('  ui-linux:\n', 1)[1].split('\n  #', 1)[0]
        self.assertIn('runs-on: ubuntu-24.04', job)
        self.assertIn('cargo clippy -p crabfarm-ui --all-targets --locked -- -D warnings', job)
        self.assertIn('cargo test -p crabfarm-ui --locked', job)
        self.assertIn('cargo build -p crabfarm -p crabfarm-ui --bins --locked', job)

    def test_release_builds_and_tests_ui_explicitly_on_every_platform(self):
        step = release_step('Release UI build and test')
        self.assertNotIn('if:', step)
        self.assertIn('cargo build --release --locked -p crabfarm-ui --bin crabfarm-ui', step)
        self.assertIn('cargo test --release --locked -p crabfarm-ui --bin crabfarm-ui', step)
        self.assertLess(release_build_job().index('name: Release UI build and test'),
                        release_build_job().index('name: Stage package'))

    def test_release_checkout_includes_tags_for_ui_build_channel(self):
        checkout = release_build_job().split('      - uses: actions/checkout@', 1)[1]
        checkout = checkout.split('\n      - name:', 1)[0]
        self.assertIn('ref: ${{ needs.verify.outputs.sha }}', checkout)
        self.assertIn('fetch-depth: 0', checkout)


@unittest.skipUnless(BASH, 'requires Bash to run the release staging step')
class ReleaseStagingTests(unittest.TestCase):
    def stage(self, target, *, ui, cross_target=None):
        with tempfile.TemporaryDirectory(prefix='crabfarm release ',
                                         dir=pathlib.Path(os.environ['LOCALAPPDATA']) / 'Temp/opencode'
                                         if os.name == 'nt' else None) as temporary:
            root = pathlib.Path(temporary)
            binaries = root / 'target'
            if cross_target:
                binaries /= cross_target
            binaries /= 'release'
            binaries.mkdir(parents=True)
            suffix = '.exe' if 'windows' in target else ''
            names = ['crabfarm', 'crabfarmd', 'cargo-crabfarm']
            if ui:
                names.append('crabfarm-ui')
            for name in names:
                (binaries / (name + suffix)).write_text(name)
            for name in ['LICENSE', 'README.md']:
                (root / name).write_text(name)
            script = textwrap.dedent(release_step('Stage package').split('run: |\n', 1)[1])
            script = script.replace('${{ matrix.target }}', target)
            env = dict(os.environ, RELEASE_TAG='v1.2.3', GITHUB_ENV=str(root / 'github-env'))
            env.pop('CARGO_BUILD_TARGET', None)
            if cross_target:
                env['CARGO_BUILD_TARGET'] = cross_target
            if os.name == 'nt':
                env['PATH'] = str(pathlib.Path(BASH).parent) + os.pathsep + os.environ['PATH']
            script_path = root / 'stage.sh'
            script_path.write_text(script, newline='\n')
            result = subprocess.run([BASH, 'stage.sh'], cwd=root, env=env,
                                    capture_output=True, text=True, timeout=30)
            staged = root / f'dist/crabfarm-1.2.3-{target}'
            files = {path.name: path.read_text(encoding='utf-8') for path in staged.iterdir()} if staged.is_dir() else {}
            return result, files

    def test_packages_include_all_four_binaries(self):
        for target in TARGETS:
            with self.subTest(target=target):
                result, files = self.stage(target, ui=True)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                suffix = '.exe' if 'windows' in target else ''
                expected = {name + suffix: name for name in [
                    'crabfarm', 'crabfarmd', 'cargo-crabfarm', 'crabfarm-ui',
                ]}
                expected.update({'LICENSE': 'LICENSE', 'README.md': 'README.md'})
                self.assertEqual(files, expected)

    def test_cross_compiled_arm_package_uses_the_target_output(self):
        target = 'aarch64-apple-darwin'
        result, files = self.stage(target, ui=True, cross_target=target)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(set(files), {
            'crabfarm', 'crabfarmd', 'cargo-crabfarm', 'crabfarm-ui',
            'LICENSE', 'README.md',
        })

    def test_missing_ui_fails_packaging_on_every_platform(self):
        for target in TARGETS:
            with self.subTest(target=target):
                result, _ = self.stage(target, ui=False)
                self.assertNotEqual(result.returncode, 0, 'must not ship an incomplete archive')
                self.assertIn('crabfarm-ui', result.stderr)


if __name__ == '__main__':
    unittest.main()
