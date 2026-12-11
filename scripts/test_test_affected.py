#!/usr/bin/env python3
"""Planner regression tests; no Cargo builds, farm jobs or load tests."""

import os
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch
from pathlib import Path

from test_affected import (build_plan, build_workspace_plan, cargo_metadata,
                           in_nested_repository, isolate_ui_command, ui_lifecycle_command, ui_worktree_target)


class PlanTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(
            dir=Path(os.environ["LOCALAPPDATA"]) / "Temp/opencode" if os.name == "nt" else None)
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for path in ("src/lib.rs", "src/main.rs", "tests/alpha.rs", "tests/beta.rs",
                     "ui/src/main.rs", "ui/tests/window.rs"):
            target = self.root / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.touch()

    def plan(self, *files, verify=False):
        return build_plan(self.root, files, verify=verify)

    def test_library_changes_test_the_package_once(self):
        self.assertEqual(self.plan("src/proto.rs", "src/node.rs"), [
            ["cargo", "fmt", "--all", "--check"],
            ["cargo", "test", "--locked", "--lib"],
        ])

    def test_changed_integration_targets_are_combined_and_deduplicated(self):
        self.assertEqual(self.plan("tests/alpha.rs", "tests/alpha.rs", "tests/beta.rs"), [
            ["cargo", "fmt", "--all", "--check"],
            ["cargo", "test", "--locked", "--test", "alpha", "--test", "beta"],
        ])

    def test_global_changes_replace_narrow_tests(self):
        for path in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml"):
            with self.subTest(path=path):
                self.assertEqual(self.plan(path, "src/node.rs", "tests/alpha.rs"), [
                    ["cargo", "fmt", "--all", "--check"],
                    ["cargo", "test", "--locked"],
                ])

    def test_ci_changes_select_gate_regressions(self):
        for path in ('.github/workflows/ci.yml', '.github/workflows/release.yml',
                     'scripts/ci_plan.py', 'scripts/check_release_ci.py',
                     'scripts/test_ci_gates.py', 'scripts/test_ci_workflow.py'):
            with self.subTest(path=path):
                self.assertIn(['python', '-B', '-m', 'unittest', 'discover',
                               '-s', 'scripts', '-p', 'test_ci*.py'], self.plan(path))

    def test_docs_only_do_not_run_code_checks(self):
        self.assertEqual(self.plan("README.md", "docs/RELEASING.md"), [])

    def test_documentation_with_an_existing_test_selects_that_test(self):
        self.assertEqual(self.plan("docs/GETTING-STARTED.md", "website/guide.html"), [
            ["cargo", "test", "--locked", "--test", "cf27_docs"],
        ])

    def test_shared_test_helpers_select_all_integration_targets_once(self):
        self.assertEqual(self.plan("tests/common/mod.rs", "tests/alpha.rs"), [
            ["cargo", "fmt", "--all", "--check"],
            ["cargo", "test", "--locked", "--tests"],
        ])

    def test_deleted_target_falls_back_to_integration_gate(self):
        self.assertIn(["cargo", "test", "--locked", "--tests"], self.plan("tests/deleted.rs"))

    def test_binary_changes_select_binary_tests_not_library_tests(self):
        self.assertIn(["cargo", "test", "--locked", "--bins"], self.plan("src/main.rs"))
        self.assertNotIn(["cargo", "test", "--locked", "--lib"], self.plan("src/main.rs"))

    def test_fixture_changes_select_integration_tests(self):
        self.assertIn(["cargo", "test", "--locked", "--tests"], self.plan("tests/fixture/util/build.rs"))

    def test_verify_library_change_uses_one_full_test_invocation(self):
        plan = self.plan("src/node.rs", "tests/alpha.rs", verify=True)
        self.assertIn(["cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"], plan)
        self.assertEqual([c for c in plan if c[:2] == ["cargo", "test"]], [
            ["cargo", "test", "--locked"],
        ])

    def test_ui_has_its_own_manifest(self):
        plan = self.plan("ui/src/main.rs")
        self.assertEqual(plan, [
            ["cargo", "fmt", "--manifest-path", "ui/Cargo.toml", "--check"],
            ["cargo", "test", "--manifest-path", "ui/Cargo.toml", "--locked", "--bin", "crabfarm-ui"],
        ])

    def test_ui_integration_changes_still_use_only_unit_harness_at_commit(self):
        for path in ("ui/tests/windows_subsystem.rs", "ui/build.rs", "ui/Cargo.toml", "ui/Cargo.lock"):
            with self.subTest(path=path):
                tests = [c for c in self.plan(path) if c[:2] == ["cargo", "test"]]
                self.assertEqual(tests, [["cargo", "test", "--manifest-path", "ui/Cargo.toml",
                                          "--locked", "--bin", "crabfarm-ui"]])

    def test_ui_verification_retains_executable_integration_tests(self):
        plan = self.plan("ui/tests/windows_subsystem.rs", verify=True)
        self.assertIn(["cargo", "test", "--manifest-path", "ui/Cargo.toml", "--locked"], plan)
        self.assertIn(["cargo", "build", "--manifest-path", "ui/Cargo.toml", "--locked"], plan)

    def test_ui_worktrees_have_distinct_output_directories(self):
        metadata = {"target_directory": str(self.root / "shared-target")}
        first = ui_worktree_target(self.root, metadata)
        second = ui_worktree_target(self.root / "other", metadata)
        self.assertNotEqual(first, second)
        self.assertEqual(first.parent, second.parent)
        self.assertEqual(first.parent, self.root / "crabfarm-ui-worktrees")

    def test_ui_clippy_target_dir_is_before_rustc_arguments(self):
        metadata = {"target_directory": str(self.root / "shared-target")}
        command = ["cargo", "clippy", "--manifest-path", "ui/Cargo.toml", "--", "-D", "warnings"]
        isolated = isolate_ui_command(command, self.root, metadata)
        self.assertLess(isolated.index("--target-dir"), isolated.index("--"))
        self.assertEqual(isolated[-3:], ["--", "-D", "warnings"])

    def test_ui_isolation_never_redirects_the_selfhosted_root_build(self):
        metadata = {"target_directory": str(self.root / "shared-target")}
        command = ["cargo", "build", "--locked"]
        self.assertEqual(isolate_ui_command(command, self.root, metadata), command)
        command = ["cargo", "test", "--locked", "-p", "crabfarm-ui", "--bin", "crabfarm-ui"]
        self.assertIn("--target-dir", isolate_ui_command(command, self.root, metadata))

    def test_ui_compilation_limits_jobs_without_overriding_wrapper_or_test_scope(self):
        metadata = {"target_directory": str(self.root / "shared-target")}
        for action in ("test", "build", "check", "clippy"):
            command = ["cargo", action, "--locked", "-p", "crabfarm-ui", "--bin", "crabfarm-ui"]
            isolated = isolate_ui_command(command, self.root, metadata)
            self.assertEqual(isolated[isolated.index("--jobs") + 1], "2")
            self.assertEqual(isolated[:len(command)], command)
            self.assertNotIn("--config", isolated)
        formatting = ["cargo", "fmt", "-p", "crabfarm-ui", "--check"]
        self.assertEqual(isolate_ui_command(formatting, self.root, metadata), formatting)

    def test_windows_ui_checks_use_the_helper_and_preserve_unit_scope(self):
        for args, action in [
            (["build"], "VerifyBuild"), (["test"], "VerifyTest"),
            (["test", "--bin", "crabfarm-ui"], "TestUnit"),
            (["check", "--all-targets"], "VerifyCheck"),
            (["clippy", "--all-targets", "--", "-D", "warnings"], "VerifyClippy"),
        ]:
            command = ["cargo", args[0], "-p", "crabfarm-ui", "--locked", *args[1:]]
            self.assertEqual(ui_lifecycle_command(command),
                             ["pwsh", "-NoProfile", "-File", "scripts/ui-worktree.ps1", action])
        self.assertIsNone(ui_lifecycle_command(["cargo", "build", "-p", "crabfarm"]))

    def test_tooling_changes_run_the_planner_tests_once(self):
        self.assertEqual(self.plan(".githooks/pre-commit", "scripts/test_affected.py"), [
            ["python", "-B", "-m", "unittest", "discover", "-s", "scripts", "-p", "test_test_affected.py"],
        ])

    def test_dev_watcher_changes_select_recovery_tests(self):
        for path in ("scripts/dev-watch.ps1", "scripts/dev-watch-supervisor.ps1", "scripts/test_dev_watch.py"):
            with self.subTest(path=path), patch("test_affected.os.name", "nt"):
                self.assertIn(["python", "-B", "-m", "unittest", "discover", "-s", "scripts", "-p", "test_dev_watch.py"],
                              self.plan(path))

    def test_nested_worktrees_are_not_changes_in_the_parent_checkout(self):
        nested = self.root / ".dev/worktree/other"
        nested.mkdir(parents=True)
        (nested / ".git").write_text("gitdir: elsewhere")
        self.assertTrue(in_nested_repository(self.root, ".dev/worktree/other/src/lib.rs"))
        self.assertFalse(in_nested_repository(self.root, "src/lib.rs"))

    def test_mixed_root_and_ui_checks_do_not_format_root_twice(self):
        plan = self.plan("src/node.rs", "ui/src/main.rs")
        self.assertEqual(sum(c == ["cargo", "fmt", "--all", "--check"] for c in plan), 1)
        self.assertIn(["cargo", "fmt", "--manifest-path", "ui/Cargo.toml", "--check"], plan)


class WorkspaceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(
            dir=Path(os.environ["LOCALAPPDATA"]) / "Temp/opencode" if os.name == "nt" else None)
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.metadata = {"workspace_members": ["core", "node", "cli"], "packages": []}
        for name, dependencies in (("core", []), ("node", ["core"]), ("cli", ["node"])):
            directory = self.root / "crates" / name
            directory.mkdir(parents=True)
            self.metadata["packages"].append({
                "id": name, "name": name, "manifest_path": str(directory / "Cargo.toml"),
                "targets": [{"kind": ["lib"], "name": name, "src_path": str(directory / "src/lib.rs")}],
                "dependencies": [{"path": str(self.root / "crates" / dep)} for dep in dependencies],
            })

    def plan(self, *files, verify=False):
        return build_workspace_plan(self.root, files, self.metadata, verify=verify)

    def test_ui_assets_and_removed_library_have_package_owners(self):
        self.metadata["workspace_members"] += ["root", "ui"]
        for name, folder in [("root", self.root), ("ui", self.root / "ui")]:
            self.metadata["packages"].append({
                "id": name, "name": "crabfarm-ui" if name == "ui" else name,
                "manifest_path": str(folder / "Cargo.toml"), "targets": [], "dependencies": [],
            })
        for path in ["ui/fonts/Inter-Regular.ttf", "ui/icons/tray.rgba"]:
            self.assertIn(["cargo", "build", "--locked", "-p", "crabfarm-ui"],
                          self.plan(path, verify=True))
        plan = self.plan("crates/removed/src/lib.rs")
        self.assertEqual(sum(c[:2] == ["cargo", "test"] for c in plan), 5)

    def test_changed_package_tests_once(self):
        self.assertEqual(self.plan("crates/core/src/lib.rs", "crates/core/src/config.rs"), [
            ["cargo", "fmt", "-p", "core", "--check"],
            ["cargo", "test", "--locked", "-p", "core", "--lib"],
        ])

    def test_runtime_msvc_probe_selects_compiler_and_verify_consumers(self):
        compiler = self.metadata["packages"][0]
        compiler["name"] = "crabfarm-compiler"
        compiler["manifest_path"] = str(self.root / "crates/crabfarm-compiler/Cargo.toml")
        self.metadata["packages"][1]["dependencies"] = [{"path": str(self.root / "crates/crabfarm-compiler")}]
        for name in ("cdylib", "dylib", "native-inputs"):
            with self.subTest(probe=name):
                path = f"scripts/probe-msvc-{name}.ps1"
                self.assertIn(["cargo", "test", "--locked", "-p", "crabfarm-compiler", "--lib"], self.plan(path))
                plan = self.plan(path, verify=True)
                self.assertIn(["cargo", "test", "--locked", "-p", "crabfarm-compiler"], plan)
                self.assertIn(["cargo", "check", "--locked", "-p", "node", "--all-targets"], plan)
                self.assertFalse(any("cli" in cmd for cmd in plan))

    def test_verify_checks_direct_consumers_without_retesting_them(self):
        plan = self.plan("crates/core/src/lib.rs", verify=True)
        self.assertIn(["cargo", "check", "--locked", "-p", "node", "--all-targets"], plan)
        self.assertEqual([c for c in plan if c[:2] == ["cargo", "test"]], [
            ["cargo", "test", "--locked", "-p", "core"],
        ])
        self.assertFalse(any("cli" in c for c in plan))

    def test_changed_dependent_is_not_compile_checked_twice(self):
        plan = self.plan("crates/core/src/lib.rs", "crates/node/src/lib.rs", verify=True)
        self.assertNotIn(["cargo", "check", "--locked", "-p", "node", "--all-targets"], plan)
        self.assertIn(["cargo", "check", "--locked", "-p", "cli", "--all-targets"], plan)

    def test_global_change_selects_workspace_members_including_nondefault(self):
        plan = self.plan("Cargo.lock", "crates/core/src/lib.rs")
        self.assertEqual([c for c in plan if c[:2] == ["cargo", "test"]], [
            ["cargo", "test", "--locked", "-p", "cli"],
            ["cargo", "test", "--locked", "-p", "core"],
            ["cargo", "test", "--locked", "-p", "node"],
        ])

    def test_formatting_shares_one_invocation_before_package_scoped_tests(self):
        self.assertEqual(self.plan("crates/core/src/lib.rs", "crates/node/src/lib.rs"), [
            ["cargo", "fmt", "-p", "core", "-p", "node", "--check"],
            ["cargo", "test", "--locked", "-p", "core", "--lib"],
            ["cargo", "test", "--locked", "-p", "node", "--lib"],
        ])

    def test_different_test_scopes_are_not_widened_by_batching(self):
        plan = self.plan("crates/core/src/lib.rs", "crates/node/Cargo.toml")
        self.assertEqual([c for c in plan if c[:2] == ["cargo", "test"]], [
            ["cargo", "test", "--locked", "-p", "core", "--lib"],
            ["cargo", "test", "--locked", "-p", "node"],
        ])

    def test_verification_preserves_compiler_commands_and_consumer_checks(self):
        plan = self.plan("crates/core/src/lib.rs", "crates/node/src/lib.rs", verify=True)
        self.assertEqual(plan, [
            ["cargo", "fmt", "-p", "core", "-p", "node", "--check"],
            ["cargo", "build", "--locked", "-p", "core"],
            ["cargo", "clippy", "--locked", "-p", "core", "--all-targets", "--", "-D", "warnings"],
            ["cargo", "test", "--locked", "-p", "core"],
            ["cargo", "build", "--locked", "-p", "node"],
            ["cargo", "clippy", "--locked", "-p", "node", "--all-targets", "--", "-D", "warnings"],
            ["cargo", "test", "--locked", "-p", "node"],
            ["cargo", "check", "--locked", "-p", "cli", "--all-targets"],
        ])

    def test_batching_preserves_every_package_and_scope(self):
        def expand(commands):
            expanded = []
            for command in commands:
                packages, scope = [], []
                index = 0
                while index < len(command):
                    if command[index] == "-p":
                        packages.append(command[index + 1])
                        index += 2
                    else:
                        scope.append(command[index])
                        index += 1
                expanded.extend((package, tuple(scope)) for package in packages)
            return sorted(expanded)

        for files in (("Cargo.lock",), ("crates/core/src/lib.rs", "crates/node/src/lib.rs"),
                      ("crates/core/tests/common/mod.rs", "crates/node/Cargo.toml")):
            for verify in (False, True):
                with self.subTest(files=files, verify=verify):
                    with patch("test_affected.batch_workspace_commands", side_effect=lambda commands: commands):
                        original = self.plan(*files, verify=verify)
                    batched = self.plan(*files, verify=verify)
                    self.assertEqual(expand(original), expand(batched))
                    self.assertEqual([c for c in original if c[:2] != ["cargo", "fmt"]],
                                     [c for c in batched if c[:2] != ["cargo", "fmt"]])

    def test_named_targets_remain_package_scoped_even_with_matching_names(self):
        for package in self.metadata["packages"][:2]:
            package["targets"].append({"kind": ["test"], "name": "scenario",
                                       "src_path": str(Path(package["manifest_path"]).parent / "tests/scenario.rs")})
        plan = self.plan("crates/core/tests/scenario.rs", "crates/node/tests/scenario.rs")
        self.assertEqual([c for c in plan if c[:2] == ["cargo", "test"]], [
            ["cargo", "test", "--locked", "-p", "core", "--test", "scenario"],
            ["cargo", "test", "--locked", "-p", "node", "--test", "scenario"],
        ])

    def test_member_manifest_changes_are_package_scoped(self):
        self.assertEqual(self.plan("crates/node/Cargo.toml"), [
            ["cargo", "fmt", "-p", "node", "--check"],
            ["cargo", "test", "--locked", "-p", "node"],
        ])

    def test_unknown_deleted_crate_falls_back_to_workspace(self):
        self.assertEqual(self.plan("crates/deleted/src/lib.rs"), self.plan("Cargo.toml"))

    def test_docs_only_select_nothing(self):
        self.assertEqual(self.plan("crates/core/README.md"), [])

    def test_workspace_ui_commit_gate_never_builds_normal_executable(self):
        directory = self.root / "ui"
        directory.mkdir()
        self.metadata["workspace_members"].append("ui")
        self.metadata["packages"].append({
            "id": "ui", "name": "crabfarm-ui", "manifest_path": str(directory / "Cargo.toml"),
            "targets": [
                {"kind": ["bin"], "name": "crabfarm-ui", "src_path": str(directory / "src/main.rs")},
                {"kind": ["test"], "name": "windows_subsystem", "src_path": str(directory / "tests/windows_subsystem.rs")},
            ], "dependencies": [],
        })
        for path in ("ui/src/main.rs", "ui/tests/windows_subsystem.rs", "ui/Cargo.toml", "Cargo.lock"):
            with self.subTest(path=path):
                tests = [c for c in self.plan(path) if c[:2] == ["cargo", "test"] and "crabfarm-ui" in c]
                self.assertEqual(tests, [["cargo", "test", "--locked", "-p", "crabfarm-ui",
                                          "--bin", "crabfarm-ui"]])
        self.assertIn(["cargo", "test", "--locked", "-p", "crabfarm-ui"],
                      self.plan("ui/tests/windows_subsystem.rs", verify=True))

    def test_metadata_routing_activates_workspace_planner(self):
        files = ["crates/node/src/lib.rs"]
        self.assertEqual(build_plan(self.root, files, metadata=self.metadata), self.plan(*files))

    def test_custom_integration_target_names_come_from_metadata(self):
        package = self.metadata["packages"][0]
        package["targets"].append({"kind": ["test"], "name": "custom_harness",
                                   "src_path": str(self.root / "crates/core/tests/scenario.rs")})
        self.assertEqual(self.plan("crates/core/tests/scenario.rs"), [
            ["cargo", "fmt", "-p", "core", "--check"],
            ["cargo", "test", "--locked", "-p", "core", "--test", "custom_harness"],
        ])

    def test_shared_helpers_supersede_individual_targets(self):
        self.assertIn(["cargo", "test", "--locked", "-p", "core", "--tests"],
                      self.plan("crates/core/tests/common/mod.rs", "crates/core/src/lib.rs"))

    def test_real_cargo_metadata_without_building(self):
        if not shutil.which("cargo"):
            self.skipTest("Cargo unavailable")
        (self.root / "Cargo.toml").write_text(
            '[workspace]\nmembers = ["crates/*"]\ndefault-members = ["crates/cli"]\nresolver = "3"\n')
        for name in ("core", "node", "cli"):
            directory = self.root / "crates" / name
            (directory / "src").mkdir()
            (directory / "src/lib.rs").write_text("// no builds needed\n")
            manifest = f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2024"\n'
            if name == "node":
                manifest += '[dependencies]\ncore = { path = "../core" }\n'
            (directory / "Cargo.toml").write_text(manifest)
        metadata = cargo_metadata(self.root, ["crates/core/src/lib.rs"])
        plan = build_plan(self.root, ["crates/core/src/lib.rs"], metadata=metadata, verify=True)
        self.assertIn(["cargo", "test", "--locked", "-p", "core"], plan)
        self.assertIn(["cargo", "check", "--locked", "-p", "node", "--all-targets"], plan)
        self.assertFalse((self.root / "target").exists())


class HookTests(unittest.TestCase):
    """Exercise the real shell hook in a throwaway repo with a fake Cargo."""

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(
            dir=Path(os.environ["LOCALAPPDATA"]) / "Temp/opencode" if os.name == "nt" else None)
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.source = Path(__file__).resolve().parent.parent
        self.git = shutil.which("git")
        self.shell = shutil.which("sh")
        if not self.shell and self.git:
            candidate = Path(self.git).parent.parent / "bin/sh.exe"
            if candidate.exists():
                self.shell = str(candidate)
        if not self.git or not self.shell:
            self.skipTest("Git and its POSIX shell are required")
        self.env = os.environ.copy()
        # Do not inherit an invoking git hook's repository/index overrides.
        for key in tuple(self.env):
            if key.startswith("GIT_"):
                self.env.pop(key)
        self.env["PATH"] = str(self.root / "bin") + os.pathsep + self.env["PATH"]
        self.env["FAKE_CARGO_LOG"] = str(self.root / "cargo.log")
        self.env["FAKE_CARGO_EXIT"] = "0"
        self.run_git("init", "-q")
        for rel in ("scripts/test_affected.py", "scripts/test-affected.sh", ".githooks/pre-commit"):
            dest = self.root / rel
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(self.source / rel, dest)
        (self.root / "bin").mkdir()
        if os.name == "nt":
            fake = self.root / "bin/cargo.cmd"
            fake.write_text('@echo off\necho %*>>"%FAKE_CARGO_LOG%"\nexit /b %FAKE_CARGO_EXIT%\n')
        else:
            fake = self.root / "bin/cargo"
            fake.write_text('#!/bin/sh\nprintf "%s\\n" "$*" >> "$FAKE_CARGO_LOG"\nexit "$FAKE_CARGO_EXIT"\n')
            fake.chmod(0o755)
        (self.root / "src").mkdir()
        (self.root / "src/lib.rs").write_text("// staged fixture\n")
        self.run_git("add", "src/lib.rs")

    def run_git(self, *args):
        return subprocess.check_output([self.git, *args], cwd=self.root, env=self.env, timeout=30)

    def hook(self):
        return subprocess.run([self.shell, ".githooks/pre-commit"], cwd=self.root,
                              env=self.env, capture_output=True, text=True, timeout=30)

    def test_real_hook_runs_each_selected_command_once(self):
        result = self.hook()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual((self.root / "cargo.log").read_text().splitlines(), [
            "fmt --all --check", "test --locked --lib",
        ])

    def test_failed_check_blocks_commit_and_stops_the_plan(self):
        self.env["FAKE_CARGO_EXIT"] = "7"
        self.assertNotEqual(self.hook().returncode, 0)
        self.assertEqual((self.root / "cargo.log").read_text().splitlines(), ["fmt --all --check"])

    def test_unstaged_changes_block_without_modifying_files(self):
        path = self.root / "src/lib.rs"
        path.write_text("// different unstaged fixture\n")
        result = self.hook()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Unstaged tracked changes", result.stderr)
        self.assertEqual(path.read_text(), "// different unstaged fixture\n")
        self.assertFalse((self.root / "cargo.log").exists())

    def test_merge_commit_does_not_repeat_commit_tests(self):
        self.run_git("-c", "user.name=Hook Test", "-c", "user.email=hook@example.invalid",
                     "commit", "-qm", "fixture", "--no-verify")
        head = self.run_git("rev-parse", "HEAD").decode().strip()
        (self.root / ".git/MERGE_HEAD").write_text(head + "\n")
        result = self.hook()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Merge commit", result.stdout)
        self.assertFalse((self.root / "cargo.log").exists())


if __name__ == "__main__":
    unittest.main()
