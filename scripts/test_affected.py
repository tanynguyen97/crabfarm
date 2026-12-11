#!/usr/bin/env python3
"""Bounded, change-aware local checks (CI remains the exhaustive gate).

Package ownership and direct consumers come from Cargo metadata when a workspace
is present. Module-name test filters are never used as dependency analysis.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys

GLOBAL = {"Cargo.toml", "Cargo.lock", "build.rs", "rust-toolchain",
          "rust-toolchain.toml", ".cargo/config", ".cargo/config.toml",
          ".cargo/config.example.toml"}
DOC_TEST = {"docs/GETTING-STARTED.md", "website/guide.html"}
# These scripts are executed by the compiler's Windows library tests.
RUNTIME_TEST_INPUTS = dict.fromkeys(
    (f"scripts/probe-msvc-{name}.ps1" for name in ("cdylib", "dylib", "native-inputs")),
    "crates/crabfarm-compiler/src/msvc_linking/tests.rs",
)
CI_TOOLING = {'.github/workflows/ci.yml', '.github/workflows/release.yml',
              'scripts/ci_plan.py', 'scripts/check_release_ci.py',
              'scripts/test_ci_gates.py', 'scripts/test_ci_workflow.py'}
TOOLING = CI_TOOLING | {"scripts/test_affected.py", "scripts/test_test_affected.py",
            "scripts/test-affected.sh", "scripts/verify.sh",
             "scripts/install-git-hooks.sh", "scripts/ui-worktree.ps1", "scripts/test-ui-worktree.ps1",
             "scripts/release.ps1", "scripts/release-versions.ps1", "scripts/test-release-versions.ps1",
             "scripts/publish_plan.py", "scripts/test_publish_plan.py",
              "scripts/dev-watch.ps1", "scripts/dev-watch-supervisor.ps1", "scripts/test_dev_watch.py",
              "scripts/validate-msvc-machines.py", "scripts/test_validate_msvc_machines.py"}


def ui_asset(path):
    return path.startswith(("ui/icons/", "ui/fonts/"))


def package_input(path):
    return (path.endswith(".rs") or Path(path).name in {"Cargo.toml", "Cargo.lock"}
             or "/tests/" in "/" + path or path in DOC_TEST or path in RUNTIME_TEST_INPUTS or ui_asset(path))


def ui_worktree_target(root, metadata):
    canonical = os.path.normcase(str(root.resolve())).rstrip("\\/")
    key = hashlib.sha256(canonical.encode("utf-8")).hexdigest()[:16]
    return Path(metadata["target_directory"]).parent / "crabfarm-ui-worktrees" / key


def ui_lifecycle_command(command):
    """Route Windows UI compilation through the worktree mutex and identity check."""
    if command[:2] not in (["cargo", "test"], ["cargo", "build"], ["cargo", "check"], ["cargo", "clippy"]):
        return None
    is_ui = ("--manifest-path" in command and command[command.index("--manifest-path") + 1] == "ui/Cargo.toml") or (
        "-p" in command and command[command.index("-p") + 1] == "crabfarm-ui")
    if not is_ui:
        return None
    action = {"test": "VerifyTest", "build": "VerifyBuild", "check": "VerifyCheck", "clippy": "VerifyClippy"}[command[1]]
    if command[1] == "test" and "--bin" in command:
        action = "TestUnit"
    return ["pwsh", "-NoProfile", "-File", "scripts/ui-worktree.ps1", action]


def isolate_ui_command(command, root, metadata):
    if command[:2] not in (["cargo", "test"], ["cargo", "build"], ["cargo", "check"], ["cargo", "clippy"]):
        return command
    ui = ("--manifest-path" in command and command[command.index("--manifest-path") + 1] == "ui/Cargo.toml") or (
        "-p" in command and command[command.index("-p") + 1] == "crabfarm-ui")
    if not ui:
        return command
    boundary = command.index("--") if "--" in command else len(command)
    return command[:boundary] + ["--target-dir", str(ui_worktree_target(root, metadata)),
                                 "--jobs", "2"] + command[boundary:]


def build_plan(root, files, *, verify=False, metadata=None):
    if metadata is not None:
        members = set(metadata["workspace_members"])
        packages = [p for p in metadata["packages"] if p["id"] in members]
        if len(packages) > 1 or not any(Path(p["manifest_path"]).parent == root for p in packages):
            return build_workspace_plan(root, files, metadata, verify=verify)
    files = {p.replace("\\", "/").removeprefix("./") for p in files}
    commands = []
    if files & {"scripts/validate-msvc-machines.py", "scripts/test_validate_msvc_machines.py"}:
        commands.append(["python", "-B", "-m", "unittest", "discover", "-s", "scripts", "-p", "test_validate_msvc_machines.py"])
    if files & TOOLING or any(p.startswith(".githooks/") for p in files):
        commands.append(["python", "-B", "-m", "unittest", "discover",
                         "-s", "scripts", "-p", "test_test_affected.py"])
    if files & CI_TOOLING:
        commands.append(['python', '-B', '-m', 'unittest', 'discover',
                         '-s', 'scripts', '-p', 'test_ci*.py'])
    if os.name == "nt" and files & {"scripts/ui-worktree.ps1", "scripts/test-ui-worktree.ps1"}:
        commands.append(["pwsh", "-NoProfile", "-File", "scripts/test-ui-worktree.ps1"])
    if files & {"scripts/publish_plan.py", "scripts/test_publish_plan.py"}:
        commands.append(["python", "-B", "-m", "unittest", "discover", "-s", "scripts", "-p", "test_publish_plan.py"])
    if files & {"scripts/release.ps1", "scripts/release-versions.ps1", "scripts/test-release-versions.ps1"}:
        commands.append(["pwsh", "-NoProfile", "-File", "scripts/test-release-versions.ps1"])

    if os.name == "nt" and files & {"scripts/dev-watch.ps1", "scripts/dev-watch-supervisor.ps1", "scripts/test_dev_watch.py"}:
        commands.append(["python", "-B", "-m", "unittest", "discover", "-s", "scripts", "-p", "test_dev_watch.py"])

    global_change = bool(files & GLOBAL)
    library = any(p.startswith("src/") and p.endswith(".rs")
                  and p != "src/main.rs" and not p.startswith("src/bin/") for p in files)
    binaries = any(p == "src/main.rs" or p.startswith("src/bin/") for p in files)
    all_tests = any(p.startswith("tests/") and not (
        Path(p).parent == Path("tests") and p.endswith(".rs") and (root / p).is_file()
    ) for p in files)
    targets = {Path(p).stem for p in files if p.startswith("tests/")
               and Path(p).parent == Path("tests") and p.endswith(".rs")}
    if files & DOC_TEST:
        targets.add("cf27_docs")

    rust = global_change or any(p.endswith(".rs") and p.startswith(("src/", "tests/")) for p in files)
    relevant = rust or all_tests or bool(targets)
    if rust:
        commands.append(["cargo", "fmt", "--all", "--check"])
    if verify and relevant:
        commands.append(["cargo", "build", "--locked"])
        commands.append(["cargo", "clippy", "--all-targets", "--locked", "--", "-D", "warnings"])
    if global_change or (verify and (library or binaries)):
        commands.append(["cargo", "test", "--locked"])
    elif relevant:
        # --tests includes library and binary unit tests, so don't add --lib or
        # individual targets as well. One invocation, each test target once.
        args = ["--tests"] if all_tests else (
            (["--lib"] if library else []) + (["--bins"] if binaries else [])
            + [arg for target in sorted(targets) for arg in ("--test", target)])
        if args:
            commands.append(["cargo", "test", "--locked", *args])

    ui_files = {p for p in files if p.startswith("ui/")}
    ui_rust = any(p.endswith(".rs") or p in {"ui/Cargo.toml", "ui/Cargo.lock"}
                  or ui_asset(p) for p in ui_files)
    if ui_rust:
        prefix = ["--manifest-path", "ui/Cargo.toml"]
        # UI is an independent package; --all would also format its root path
        # dependency and duplicate the root formatting check.
        commands.append(["cargo", "fmt", *prefix, "--check"])
        if verify:
            commands.append(["cargo", "build", *prefix, "--locked"])
            commands.append(["cargo", "clippy", *prefix, "--all-targets", "--locked", "--", "-D", "warnings"])
        # Integration tests require Cargo to link the normal UI executable,
        # which Windows locks while it is running. The unit harness has its
        # own deps/ executable; leave normal executable builds to verification.
        commands.append(["cargo", "test", *prefix, "--locked",
                         *([] if verify else ["--bin", "crabfarm-ui"])])
    elif verify and (global_change or library):
        # Direct consumer, like CCM's deferred reverse-dependent compile gate.
        commands.append(["cargo", "check", "--manifest-path", "ui/Cargo.toml", "--all-targets", "--locked"])

    if files & {"scripts/install.sh", "scripts/test-install-sh.sh"}:
        commands += [["sh", "-n", "scripts/install.sh"], ["sh", "scripts/test-install-sh.sh"]]
    return commands


def batch_workspace_commands(commands):
    """Format all selected packages once, before any expensive compilation.

    Keep compiler commands unchanged: combining packages can unify dependency
    features differently, changing the coverage of package-scoped tests.
    """
    formatting = ["cargo", "fmt"]
    remaining = []
    for command in commands:
        if command[:2] == ["cargo", "fmt"]:
            package_index = command.index("-p")
            formatting.extend(command[package_index:package_index + 2])
        else:
            remaining.append(command)
    return ([formatting + ["--check"]] if len(formatting) > 2 else []) + remaining


def build_workspace_plan(root, files, metadata, *, verify=False):
    """Select workspace packages by longest manifest-directory ownership.

    --no-deps metadata includes local dependency paths without resolving/downloading
    the external dependency graph. Workspace default-members never narrow the gate.
    """
    root = root.resolve()
    files = {p.replace("\\", "/").removeprefix("./") for p in files}
    members = set(metadata["workspace_members"])
    packages = {p["id"]: p for p in metadata["packages"] if p["id"] in members}
    directories = {pid: Path(p["manifest_path"]).parent.resolve() for pid, p in packages.items()}
    ownership = {pid: set() for pid in packages}
    global_change = bool(files & GLOBAL)
    for path in files:
        # Keep docs and non-Rust ancillary files out of the package test gate.
        if not package_input(path):
            continue
        path = RUNTIME_TEST_INPUTS.get(path, path)
        absolute = (root / path).resolve()
        candidates = [pid for pid, directory in directories.items() if absolute.is_relative_to(directory)]
        if path.startswith("crates/") and not any(directories[pid] != root for pid in candidates):
            global_change = True
        elif candidates:
            owner = max(candidates, key=lambda pid: len(directories[pid].parts))
            ownership[owner].add(path)
        elif path.startswith("ui/"):
            # An excluded UI remains its own package gate below.
            continue
        else:
            # Removed or relocated package ownership is unknown: fail conservative.
            global_change = True
    selected = set(packages) if global_change else {pid for pid, owned in ownership.items() if owned}
    commands = []
    for pid in sorted(selected, key=lambda pid: packages[pid]["name"]):
        package = packages[pid]
        prefix = ["-p", package["name"]]
        owned = ownership[pid]
        targets = package["targets"]
        commands.append(["cargo", "fmt", *prefix, "--check"])
        if verify:
            commands.append(["cargo", "build", "--locked", *prefix])
            commands.append(["cargo", "clippy", "--locked", *prefix, "--all-targets", "--", "-D", "warnings"])
        full = global_change or verify or any(Path(p).name in {"Cargo.toml", "Cargo.lock", "build.rs"} for p in owned)
        args = []
        if not full:
            relative = {str((root / p).relative_to(directories[pid])).replace("\\", "/") for p in owned}
            tests = {t["name"] for t in targets if "test" in t["kind"]
                     and str(Path(t["src_path"]).resolve()) in {str((root / p).resolve()) for p in owned}}
            test_paths = {p for p in relative if p.startswith("tests/")}
            if test_paths and len(tests) != len(test_paths):
                args = ["--tests"]
            else:
                source = any(not p.startswith("tests/") for p in relative)
                if source and any("lib" in t["kind"] or "proc-macro" in t["kind"] for t in targets):
                    args.append("--lib")
                if source and any("bin" in t["kind"] for t in targets):
                    args.append("--bins")
                args += [arg for name in sorted(tests) for arg in ("--test", name)]
                if owned & DOC_TEST:
                    if any(t["name"] == "cf27_docs" for t in targets):
                        if "cf27_docs" not in tests:
                            args += ["--test", "cf27_docs"]
                    else:
                        full = True
        if package["name"] == "crabfarm-ui" and not verify:
            # Preserve the unit-only commit gate if the UI joins the workspace,
            # including manifest/global changes and changed integration tests.
            full = False
            args = ["--bin", "crabfarm-ui"]
        # Packages without lib/bin targets still get their default test gate.
        commands.append(["cargo", "test", "--locked", *prefix, *([] if full else args)])

    if verify and not global_change:
        selected_directories = {directories[pid] for pid in selected}
        consumers = {pid for pid, p in packages.items() if pid not in selected and any(
            dep.get("path") and Path(dep["path"]).resolve() in selected_directories
            for dep in p.get("dependencies", []))}
        for pid in sorted(consumers, key=lambda pid: packages[pid]["name"]):
            commands.append(["cargo", "check", "--locked", "-p", packages[pid]["name"], "--all-targets"])

    # Reuse non-workspace checks without running root tests a second time.
    extra = files & TOOLING | {p for p in files if p.startswith(".githooks/")}
    extra |= files & {"scripts/install.sh", "scripts/test-install-sh.sh"}
    ui_member = any(directory == root / "ui" for directory in directories.values())
    if not ui_member:
        extra |= {p for p in files if p.startswith("ui/")}
    extras = build_plan(root, extra, verify=verify)
    if not ui_member and verify and selected and not any(p.startswith("ui/") for p in extra) and (root / "ui/Cargo.toml").exists():
        extras.append(["cargo", "check", "--manifest-path", "ui/Cargo.toml", "--all-targets", "--locked"])
    return extras + batch_workspace_commands(commands)


def cargo_metadata(root, files):
    relevant = any(package_input(p) or p in GLOBAL for p in files)
    if not relevant or not (root / "Cargo.toml").exists():
        return None
    return json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
        cwd=root, timeout=60))


def git(root, *args):
    return subprocess.check_output(["git", *args], cwd=root, timeout=30)


def paths(payload):
    return {p.decode("utf-8", errors="surrogateescape") for p in payload.split(b"\0") if p}


def changed_files(root, base):
    anchor = git(root, "merge-base", "HEAD", base).decode().strip()
    # Disable rename detection so both deleted and added ownership are selected.
    tracked = paths(git(root, "diff", "--no-renames", "--name-only", "-z", anchor))
    untracked = paths(git(root, "ls-files", "--others", "--exclude-standard", "-z"))
    return tracked | {p for p in untracked if not in_nested_repository(root, p)}


def in_nested_repository(root, path):
    parent = (root / path).parent
    while parent != root:
        if (parent / ".git").exists():
            return True
        parent = parent.parent
    return False


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--staged", action="store_true")
    mode.add_argument("--changed-from", metavar="REF")
    parser.add_argument("--verify", action="store_true", help="include affected build/lint/integration checks")
    parser.add_argument("--dry-run", action="store_true", help="print commands without running them")
    args = parser.parse_args()
    root = Path(git(Path.cwd(), "rev-parse", "--show-toplevel").decode().strip())
    if args.staged:
        if subprocess.run(["git", "rev-parse", "-q", "--verify", "MERGE_HEAD"],
                          cwd=root, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                          timeout=30).returncode == 0:
            print("Merge commit: skipping duplicate commit checks; run scripts/verify.sh on the merged result.")
            return 0
        files = paths(git(root, "diff", "--cached", "--no-renames", "--name-only", "-z"))
        # Cargo reads the working tree, not the index. Never certify a different
        # snapshot, and never silently stash or alter the developer's files.
        dirty = paths(git(root, "diff", "--no-renames", "--name-only", "-z"))
        if files and dirty and not args.dry_run:
            print("Unstaged tracked changes: cannot validate the staged snapshot. "
                  "Stage or stash them explicitly, then retry.", file=sys.stderr)
            return 1
    else:
        files = changed_files(root, args.changed_from)
    metadata = cargo_metadata(root, files)
    commands = build_plan(root, files, verify=args.verify, metadata=metadata)
    if metadata is not None:
        commands = [
            (ui_lifecycle_command(c) if os.name == "nt" else None) or isolate_ui_command(c, root, metadata)
            for c in commands
        ]
    if not commands:
        print("No changed files require local checks.")
    for command in commands:
        print("+ " + shlex.join(command), flush=True)
        if not args.dry_run:
            actual = [sys.executable, *command[1:]] if command[0] == "python" else command
            # Resolve PATH consistently, including Windows PATHEXT commands.
            executable = shutil.which(actual[0])
            if executable is None:
                raise OSError(f"Required executable is unavailable: {actual[0]}")
            actual[0] = executable
            subprocess.run(actual, cwd=root, check=True, timeout=1800)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (subprocess.CalledProcessError, subprocess.TimeoutExpired, OSError) as error:
        print(f"Local check failed: {error}", file=sys.stderr)
        sys.exit(1)
