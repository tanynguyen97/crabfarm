# crabfarm agent rules

This file is the project policy on its own; no rule files outside this repository are required.

## Project

- crabfarm spreads rustc work over a peer-to-peer farm of Windows, macOS and Linux machines. `docs/DESIGN.md` is the specification; change it in the same commit as any behaviour it describes.
- `crates/crabfarm-protocol/src/proto.rs` is the single source of truth for wire messages; `src/proto.rs` only re-exports it for compatibility. Any incompatible change bumps `PROTO_VERSION`.
- Keep all work local to the workspace, worktree, and branch. Do not push, create remote branches, or open pull requests/merge requests unless the user explicitly requests it in the current task. Treat `merge`, `integrate`, `finish`, and `ship` as local-only actions; never infer authorization to publish.

## Workspace architecture

- Nine packages: root `crabfarm` (CLI, wrapper and daemon binaries), `ui/` (`crabfarm-ui`), and seven libraries under `crates/`: protocol, platform, compiler, storage, net, node and management, all prefixed `crabfarm-`.
- Put implementation changes in the owning library, not the compatibility re-export modules in root `src/`. Root orchestration and `src/wrapper.rs` remain in the application. Preserve public re-exports and type identity.
- Dependency direction: protocol is the base; platform and storage use protocol; compiler uses protocol/platform; net uses protocol/platform; node and management use those lower layers. No supporting library depends on the root application. Node and management must not depend on each other.
- Node owns scheduling, submission, execution and activity persistence. Management owns CLI/UI administration and communicates with the node through authenticated IPC and the daemon executable. The UI's only internal dependency is management, aliased as `crabfarm`; keep node runtime and CLI dependencies out of its presentation layer.
- The root `Cargo.lock` covers all nine packages. UI is a non-default, unpublished member; ordinary backend builds must not pull GUI dependencies. Use explicit `-p` selection for package checks, and include UI explicitly for whole-workspace audits.
- Keep all nine package versions and exact internal dependency requirements synchronized. Publish the eight non-UI packages dependency-first; use `scripts/release.ps1` and `docs/RELEASING.md` rather than editing only the root version.
- Local version-bump releases: synchronize versions/lockfile/changelog, verify, commit the reviewed release changes on `main`, confirm a clean checkout, then build the final optimized binaries. Never copy them over the running local `release\` binaries unless the user explicitly asks in the current request; while the release UI/node runs, leave the built binaries in the isolated target directory and report, leaving any stop/restart to the user. Clarify unclear commit authorization before the final build. Do not infer authorization to tag, push, publish, or open a pull request/merge request; a stable UI additionally requires the matching authorized version tag. See `docs/RELEASING.md`.
- `tests/workspace_architecture.rs` checks boundaries/version synchronization and test ownership; `crates/crabfarm-protocol/tests/protocol_compat.rs` checks stable wire encodings, while root `tests/protocol_compat.rs` checks facade type identity. Unit tests live in adjacent `src/<module>/tests.rs` modules; library integration tests live in the owning package's `tests/`. See `docs/DESIGN.md` for responsibilities and `docs/CONTRIBUTING.md` for package-aware checks.

## Build and test

- Machine-local `.cargo/config.toml` (from `.cargo/config.example.toml`): optional shared compiler cache (sccache or kache), rust-lld, build output outside the repository, `jobs = 8`, with paths that exist on that machine. Never commit `.cargo/config.toml`.
- Toolchain pinned in `rust-toolchain.toml`.
- Self-host builds and test compilation through crabfarm using the machine-local Cargo `build.rustc-wrapper` pointing to an existing crabfarm executable outside the output being rebuilt. Preserve the configured inner cache wrapper and normal equivalence/fallback rules; never unset/replace crabfarm with a direct cache wrapper merely to run checks. Cargo compiles test harnesses through crabfarm; test execution remains local. Worktree helpers and hooks must inherit this configuration while isolating UI output. Bootstrap without crabfarm only when no working wrapper exists, and report that exception explicitly; do not change persistent configuration automatically.
- Backend checks: `cargo build --workspace --exclude crabfarm-ui --locked`, `cargo clippy --workspace --exclude crabfarm-ui --all-targets --locked -- -D warnings`, `cargo test --workspace --exclude crabfarm-ui --locked` (unit tests plus the light two-node loopback integration test; no load tests, no benchmarks that burn CPU). Check UI separately with the worktree helper/verification gate; audit dependencies with `cargo deny --workspace --all-features --locked check licenses advisories sources`.
- Tests must be able to fail: show a new test failing on broken code before keeping it.
- Opt in to tracked Git hooks with `sh scripts/install-git-hooks.sh` (Git Bash on Windows). Pre-commit tests affected packages/targets once; merge commits skip duplicate commit checks. Before merging or handoff, preview `sh scripts/verify.sh --dry-run`, then run `sh scripts/verify.sh` against the appropriate base (`CRABFARM_VERIFY_BASE_REF`, default `main`). See `docs/CONTRIBUTING.md`. CI remains the exhaustive gate.

## UI worktrees (Windows)

- Use PowerShell 7.4+ and the desired worktree's `./scripts/ui-worktree.ps1 Start|Status|Stop|Build|Test` for independent UI builds and instances. The helper derives an external build directory from the canonical worktree path and builds `crabfarmd` beside the UI on Start. UI hook checks use the same isolated directory; ordinary `cargo run` remains shared and unmanaged.
- Multiple worktrees may run different UI builds concurrently. Window titles and tray tooltips identify the worktree. Stop only the target worktree's recorded UI, verifying PID, start time and executable path; never terminate processes by name or stop another worktree's UI/node. Script Stop is forced termination; tray Quit is graceful and leaves the node running.
- Stop that worktree's UI before its Build/Test or full verification; Windows locks running executables. Do not change global Cargo configuration, persistent environment, services or autostart to bypass locks. Pre-commit runs only `--bin crabfarm-ui` unit tests; executable-inspection integration tests stay in explicit verification.
- When removing a worktree, also remove its isolated external build directory once Git has unregistered the worktree. Before removal, record the canonical worktree path, helper-derived key and exact target directory; stop only its recorded UI and finish its own builds. Confirm the worktree is clean/removable and the build directory belongs exclusively to it. Cleanup is not limited to worktrees/build directories created by the current task: stale leftovers from finished tasks may be removed the same way, provided they are no longer in use and hold no uncommitted/unmerged work. A failed removal command does not block output cleanup when Git has unregistered the worktree and only an empty, locked directory remains; verify both conditions and report the retained empty directory separately. Delete the exact build directory by literal path, never the shared target/cache parent, main's build output, farm data or the main checkout's `/release/` binaries. Retain the build directory if the worktree remains registered, residual files remain, or ownership/live-process checks are uncertain. See `docs/CONTRIBUTING.md` for cleanup details.
- Build/instance isolation does not isolate farm data: homes are shared by default. Use an explicit process-local `CRABFARM_HOME` for a separate home; do not automatically create/join farms. Process-only homes differing from the sign-in home keep startup controls disabled; Windows homes matching persistent per-user `CRABFARM_HOME` may configure startup. See `ui/README.md` for commands and `docs/CONTRIBUTING.md` for hook behavior.

## Safety rules

- Every byte between machines goes over mutually authenticated TLS 1.3. No plaintext, anonymous or "insecure" mode, not even for tests (tests create a throwaway farm).
- Never log job contents, environment values, keys, tokens or join codes. Log crate names, sizes, hashes (shortened) and timings only.
- A remote result is used only when it is known to be equivalent to a local build; when in doubt, run locally (DESIGN section 10). Fallbacks are counted, never silent in stats.
- The node kills only processes it spawned and recorded (rustc jobs, rustup installs). Every child has a timeout.
- No tool command changes persistent environment, autostart or services unless the user runs an explicit opt-in command for it (P2).
