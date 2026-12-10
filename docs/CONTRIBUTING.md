# Local commit and merge checks

## Working in the nine-package workspace

Use the ownership map in [DESIGN.md](DESIGN.md#crate-architecture) and the
dependency rules in [../AGENTS.md](../AGENTS.md). Implementation belongs in the
owning library under `crates/`; most root `src/` modules are compatibility
re-exports. CLI/wrapper orchestration stays in the root, while UI presentation
stays in `ui/` and uses shared management rather than the node engine.

Unit tests live in adjacent module files: `src/<module>/tests.rs`, loaded by
`#[cfg(test)] mod tests;` in `src/<module>.rs`. Binary entry points use an
explicit path such as `#[path = "main/tests.rs"]`. Keep the existing test module
visibility so sibling-module fixtures remain accessible without exposing
production internals.

Library integration tests live in the owning package's `tests/` directory and
import that library directly. Compiler command-line regressions belong to
`crabfarm-compiler`, authenticated transport and identity/DACL tests to
`crabfarm-net`, and wire golden fixtures to `crabfarm-protocol`. Root `tests/`
retains CLI/wrapper and daemon-binary tests, multi-package end-to-end tests,
shared binary fixtures, workspace architecture checks and facade type-identity
checks. Run a moved suite with its owner, for example
`cargo test -p crabfarm-net --test cf3_transport --locked`.

All packages use the root lockfile. Backend-wide checks are:

```sh
cargo fmt --all --check
cargo build --workspace --exclude crabfarm-ui --locked
cargo clippy --workspace --exclude crabfarm-ui --all-targets --locked -- -D warnings
cargo test --workspace --exclude crabfarm-ui --locked
```

Run UI checks separately with the Windows lifecycle helper or the verification
gate below. Do not create a separate UI lockfile. Releases synchronize all nine
versions and internal requirements; see [RELEASING.md](RELEASING.md).

On the owner Windows PC, finished local release binaries belong in the gitignored
`O:\CodingRepos\crabfarm\release\` directory in `main`, not the external build
cache. Build externally with the existing self-host wrapper, then copy all four
executables together. See [local release builds](RELEASING.md#local-release-builds-on-the-owner-windows-pc)
for commands and timeout/concurrency guidance.

## Cleaning up a worktree

Removing a worktree includes cleaning up its isolated external
build output, **once Git has unregistered the worktree**. Git does not delete
external Cargo target directories automatically. On Windows, a removal command
can fail after unregistering the worktree and deleting its contents because an
open handle locks the remaining empty directory. That empty directory does not
require retaining the worktree's otherwise safe-to-delete build output.

1. Before removing the checkout, record its canonical absolute path and the exact
   build directory. The UI helper derives a key from the first 16 lowercase hex
   characters of SHA-256 over the canonical path (lowercased on Windows, with
   trailing separators removed). Its directory is
   `<parent of Cargo metadata target_directory>/crabfarm-ui-worktrees/<key>`.
   Obtain metadata from the target worktree so its machine-local configuration is
   honored; do not guess ownership from a directory name or modification time.
   Record any additional explicitly configured, exclusively owned build directory
   as well; shared targets are not cleanup candidates.
2. Finish or stop only builds launched for that worktree by the agent. Use its
   `scripts/ui-worktree.ps1 Status` and `Stop` before deleting the checkout,
   retaining the helper's PID/start-time/executable-path checks. Do not stop a node
   or unrelated process automatically; if one uses the output, retain the directory
   and report the blocker.
3. Check for uncommitted/untracked user work and remove the intended worktree
   normally. Never force removal or discard changes without explicit permission.
   Check `git worktree list --porcelain` after removal, including when the command
   reports an error. Retain build output if the worktree is still registered or
   any files remain in its checkout. If Git has unregistered it and only an empty
   directory remains, proceed with build cleanup and report that directory
   separately; do not kill unrelated processes to release its lock.
4. Once the worktree is unregistered and its checkout is absent or empty, confirm
   the recorded output is exclusively owned by that worktree and has no active
   build or executable users. Remove only that exact directory, using a literal
   path rather than a wildcard. On Windows this
   may require `Remove-Item -LiteralPath <verified-directory> -Recurse -Force`;
   this is build-artifact cleanup, not permission to force-remove the worktree.
   If checks are uncertain or deletion fails, report the retained path rather than
   broadening the deletion or killing unrelated processes.

Never delete the `crabfarm-ui-worktrees` parent, shared Cargo target directories,
compiler caches, farm data, or main's retained build output and
`O:\CodingRepos\crabfarm\release\` binaries, or the isolated output of a worktree
that is still live, registered, or holding uncommitted/unmerged work. Cleanup is
not limited to worktrees/build directories created by the current task: stale
leftovers from finished tasks may be removed using the same checks above. The main
checkout is not a disposable agent worktree.

## Hook setup

Install the tracked hooks once per clone (Python 3 and Git's POSIX shell are
required):

```sh
sh scripts/install-git-hooks.sh
```

On Windows, run this in Git Bash. Linked worktrees inherit the clone's
`core.hooksPath`; each worktree must contain the tracked hook files. The installer
refuses to overwrite another hook directory. No global Git configuration,
environment, service or autostart settings are changed.

## Commit gate

Builds and test compilation self-host through the existing machine-local Cargo
`build.rustc-wrapper` (crabfarm), preserving its inner cache wrapper. Hooks and
worktree helpers inherit this configuration; UI `--target-dir` isolation does not
disable distribution. Test execution is local. Keep the running wrapper outside
the outputs being rebuilt; bootstrap without it only if no working wrapper exists,
and explicitly report that exception rather than silently bypassing crabfarm.

Following claude-code-mux's pattern, pre-commit selects checks from the staged
paths. It does not run a full suite for every commit:

- Library changes run formatting and the package's library unit tests once.
  Module-name test filters would miss consumers; package ownership comes from metadata.
- Binary-only changes select binary unit tests. Changed top-level integration
  tests are combined into one Cargo invocation with unique `--test` targets.
- Shared test helpers, fixtures and removed targets conservatively select
  `--tests`, which already includes library/binary unit tests; no separate unit
  pass is added.
- Root manifest, lockfile, build script, toolchain and Cargo configuration changes
  select all workspace packages instead of also running narrow tests (the UI
  retains its unit-only commit exception).
- Workspace formatting is batched with explicit package selections and runs
  before compilation, avoiding repeated cargo-fmt startup and metadata work and
  failing early on formatting errors in any selected package. Compiler commands
  remain package-scoped: combining them could unify dependency features differently
  and change test coverage. UI compilation retains its isolated worktree output.
  No selected checks are skipped or previous successes reused.
- UI code/build inputs select only its binary unit-test harness at commit time
  (`cargo test --manifest-path ui/Cargo.toml --locked --bin crabfarm-ui`). This
  does not rebuild the normal `crabfarm-ui.exe`, which Windows locks while the
  development UI is running. UI integration tests, including the PE subsystem
  check, are deferred to explicit verification even when their files change.
  Hook/planner changes run
  the lightweight Python regression suite. Unix installer changes select its
  existing fake-archive test. Windows installer lifecycle tests remain CI-only:
  they must never modify a developer's installed app or persistent environment.
- Docs-only changes usually skip code tests. The two protocol-example documents
  select their existing `cf27_docs` regression test.

Formatting checks the affected package, without changing files. Since Cargo reads
the working tree rather than the index, commits with unstaged tracked changes are
rejected: stage or stash those changes explicitly. The hook never stashes, stages,
rewrites or commits files for you. Untracked files are not staged automatically.

Preview without building:

```sh
sh scripts/test-affected.sh --staged --dry-run
```

## Merging and final verification

There is deliberately no second `pre-merge-commit` or `post-merge` test gate.
Conflict-resolved merge commits (`MERGE_HEAD` present) skip pre-commit too, matching
CCM: do not replay both parents' commit tests. Fast-forward merges do not run
pre-commit either. This skip is not proof that a merge result is correct.

Before merging or handing off a branch, run the affected verification gate:

```sh
sh scripts/verify.sh --dry-run
sh scripts/verify.sh
```

It compares the actual working tree (including staged and untracked files, but
excluding untracked nested repositories/worktrees) with
the merge-base of `HEAD` and `main`. Override the base with
`CRABFARM_VERIFY_BASE_REF`. For an already merged result, use the pre-merge commit
as the base; comparing `main` with itself would otherwise select nothing.

Verification adds build and warning-free Clippy checks for affected packages.
Each selected package runs its full tests once; library changes also compile-check
direct workspace consumers not already selected. UI changes run its full package
gate. Each test target appears only once per plan; verification is a
fresh check of the combined result, not a cache of previous commit successes.
Close the development UI before explicit UI verification: its build/full test
gate still links the normal executable. The hook does not stop the UI or override
the worktree-specific target directory. UI Cargo checks append `--target-dir`
using the same absolute-worktree-path identity as `scripts/ui-worktree.ps1`;
other worktrees' running UIs and the self-hosted root wrapper are not overwritten.
UI compiler commands in both the gate and lifecycle helper use `--jobs 2` to
leave memory headroom for UI dependencies and concurrent worktrees instead
of inheriting high machine-wide backend parallelism. This is per invocation;
it changes no persistent configuration, wrapper routing or test selection.
CI remains the exhaustive cross-platform gate for code changes and every push
on `main`. PRs containing only known prose/static-site files skip compilation;
`docs/GETTING-STARTED.md` and `website/guide.html` still select code checks because
their examples have regression tests. Unknown paths conservatively select the
full suite. Formatting runs once and dependency auditing runs on every change.
Windows UI checks execute the subsystem integration test; Linux and macOS UI
checks compile and test their native companion builds.

Use the stable **CI required** check for branch protection. Its aggregate fails
on any failed/cancelled selected job and accepts skipped compilation only for a
successful documentation-only selection. Configure required PRs/checks in GitHub
repository settings; workflow files do not enable branch protection themselves.
Workflow and CI helper changes select the Python workflow/gate regressions in
local hooks and verification. No load tests or benchmarks are
selected by these scripts.

CI audits licenses, advisories and sources for the whole workspace, including UI.
`deny.toml` allows the UI's permissive license expressions, including narrowly
scoped Boost-license exceptions for the Windows clipboard adapter. Remaining
cross-platform UI maintenance-only advisories have documented exceptions; new advisories and vulnerabilities still
fail the gate. Revisit those exceptions whenever the UI stack is updated.

On Windows, UI compilation in the verification gate runs through the worktree
helper, under the same mutex and process identity check as Start and Build.
The commit hook uses the helper's unit-only mode; it does not replace the UI
executable and can run while that UI is open.

## Workspace package selection

The planner uses the current workspace's Cargo metadata for
package-aware selection using `cargo metadata --no-deps --locked` (no builds or
external dependency-graph downloads). Package ownership follows the longest
manifest-directory match, not a hard-coded `crates/` layout; custom integration
target names come from metadata too.

Commit checks select changed packages with explicit `-p` arguments. Shared test
helpers select that package's `--tests` gate; member manifest/build-script changes
select its full package gate. Root manifest/lock/toolchain changes and unknown
Rust ownership (such as a removed crate) conservatively select every workspace
member, including non-default members. Broad gates replace narrow ones.

Verification runs the selected packages' full test gates and compile-checks their
direct workspace consumers from Cargo's local dependency paths. Already-selected
consumers are not checked a second time. The UI uses package ownership;
its unit-only commit exception also applies to global changes.
The UI is now a non-default workspace member and uses the root lockfile.

Planner regressions can be run without Cargo:

```sh
python -B -m unittest discover -s scripts -p test_test_affected.py
```
