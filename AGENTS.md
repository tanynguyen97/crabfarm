# crabfarm agent rules

This file is the project policy on its own; no rule files outside this repository are required.

## Project

- crabfarm spreads rustc work over a peer-to-peer farm of Windows, macOS and Linux machines. `docs/DESIGN.md` is the specification; change it in the same commit as any behaviour it describes.
- `crates/crabfarm-protocol/src/proto.rs` is the single source of truth for wire messages; `src/proto.rs` only re-exports it for compatibility. Any incompatible change bumps `PROTO_VERSION`.

## Build and test

- Machine-local `.cargo/config.toml` (from `.cargo/config.example.toml`): optional shared compiler cache (sccache or kache), rust-lld, build output outside the repository, `jobs = 8`, with paths that exist on that machine. Never commit `.cargo/config.toml`.
- Toolchain pinned in `rust-toolchain.toml`.
- Self-host builds and test compilation through crabfarm using the machine-local Cargo `build.rustc-wrapper` pointing to an existing crabfarm executable outside the output being rebuilt. Preserve the configured inner cache wrapper and normal equivalence/fallback rules; never unset/replace crabfarm with a direct cache wrapper merely to run checks. Cargo compiles test harnesses through crabfarm; test execution remains local. Worktree helpers and hooks must inherit this configuration while isolating UI output. Bootstrap without crabfarm only when no working wrapper exists, and report that exception explicitly; do not change persistent configuration automatically.
- Checks: `cargo build`, `cargo clippy --all-targets` (no warnings), `cargo test` (unit tests plus the light two-node loopback integration test; no load tests, no benchmarks that burn CPU).
- Tests must be able to fail: show a new test failing on broken code before keeping it.
- Opt in to tracked Git hooks with `sh scripts/install-git-hooks.sh` (Git Bash on Windows). Pre-commit tests affected packages/targets once; merge commits skip duplicate commit checks. Before merging or handoff, preview `sh scripts/verify.sh --dry-run`, then run `sh scripts/verify.sh` against the appropriate base (`CRABFARM_VERIFY_BASE_REF`, default `main`). See `docs/CONTRIBUTING.md`. CI remains the exhaustive gate.

## UI worktrees (Windows)

- Use PowerShell 7.4+ and the desired worktree's `./scripts/ui-worktree.ps1 Start|Status|Stop|Build|Test` for independent UI builds and instances. The helper derives an external build directory from the canonical worktree path and builds `crabfarmd` beside the UI on Start. UI hook checks use the same isolated directory; ordinary `cargo run` remains shared and unmanaged.
- Multiple worktrees may run different UI builds concurrently. Window titles and tray tooltips identify the worktree. Stop only the target worktree's recorded UI, verifying PID, start time and executable path; never terminate processes by name or stop another worktree's UI/node. Script Stop is forced termination; tray Quit is graceful and leaves the node running.
- Stop that worktree's UI before its Build/Test or full verification; Windows locks running executables. Do not change global Cargo configuration, persistent environment, services or autostart to bypass locks. Pre-commit runs only `--bin crabfarm-ui` unit tests; executable-inspection integration tests stay in explicit verification.
- Build/instance isolation does not isolate farm data: homes are shared by default. Use an explicit process-local `CRABFARM_HOME` for a separate home; do not automatically create/join farms. Custom homes keep startup controls disabled. See `ui/README.md` for commands and `docs/CONTRIBUTING.md` for hook behavior.

## Safety rules

- Every byte between machines goes over mutually authenticated TLS 1.3. No plaintext, anonymous or "insecure" mode, not even for tests (tests create a throwaway farm).
- Never log job contents, environment values, keys, tokens or join codes. Log crate names, sizes, hashes (shortened) and timings only.
- A remote result is used only when it is known to be equivalent to a local build; when in doubt, run locally (DESIGN section 10). Fallbacks are counted, never silent in stats.
- The node kills only processes it spawned and recorded (rustc jobs, rustup installs). Every child has a timeout.
- No tool command changes persistent environment, autostart or services unless the user runs an explicit opt-in command for it (P2).
