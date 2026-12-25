# Explicit Remote Build: original roadmap and acceptance history

This is the historical roadmap for the opt-in `crabfarm remote` mode. Its
milestones and open gates are preserved as a record, not current priorities.
See [ROADMAP.md](ROADMAP.md) for the host-led roadmap and [DESIGN.md](DESIGN.md)
for shipped behavior.

**Goal:** a developer can edit on a weak machine and run a complete Cargo build
without starting Cargo, rustc, a linker, a build script or a test on that machine.
The client spends CPU and RAM on synchronizing edits, streaming diagnostics and
receiving requested artifacts. Keeping it responsive matters more than maximizing
the number of crates delegated or beating a local build on wall time.

## Current implementation

| Execution model | Where Cargo runs | What happens when a crate cannot be delegated |
| --- | --- | --- |
| Distributed Compilation (available) | On the submitting machine. Its `RUSTC_WRAPPER` sends eligible compiler invocations to peers. | Cargo continues on the submitting machine, including build scripts, tests and most final links. |
| Explicit Remote Build (profile 1) | On a trusted, explicitly enabled Windows x64 MSVC coordinator. It owns Cargo and its child processes. | The coordinator builds the crate itself. If it cannot complete the build, the client receives the error. |

The table describes two different execution modes. See [DESIGN.md](DESIGN.md#explicit-remote-build-windows-x64-msvc-profile-1)
for the narrow `remote --peer` profile and required approvals. Distributed Compilation provides:

- `crabfarm cargo <args>` to run Cargo locally with crabfarm as its rustc
  wrapper, plus an opt-in Cargo dispatcher for plain Cargo commands in
  registered repositories.
- Peer scheduling, authenticated rustc job transfer, streamed diagnostics,
  counted local retries, and existing `local_only` / `sensitive` policies.
- Selected remote rustc linking on Windows x64 MSVC under the verified profile;
  Cargo orchestration, build scripts, test execution, and unsupported linking
  remain on the submitting machine.

These features distribute eligible rustc invocations; they do not satisfy the
zero-local-build-process goal above. In particular, the dispatcher and
`prefer_remote` setting route or prioritize wrapper jobs, not Cargo itself.

The distinction matters in practice: a [435-package CCM build](FIELD-NOTES-CCM.md#4-what-it-actually-measured)
recorded 122 successful remote jobs and 154 local jobs. Even perfect placement
of eligible crates would leave work outside the wrapper. **Moving Cargo itself
to one capable machine is the first milestone; a second worker is optional.**

[DESIGN.md](DESIGN.md) specifies shipped behavior. The [distributed compilation
batch notes](DISTRIBUTED-COMPILATION-NOTES.md) track improvements to the existing
per-rustc model; they are separate from this Remote Build roadmap. The [field
notes](FIELD-NOTES-CCM.md#4-what-it-actually-measured) record why moving Cargo is
the priority over further expanding per-crate delegation.

## Remote Build contract

Remote Build means the coordinator runs Cargo and owns its complete child
process tree. It is a separate opt-in execution mode, not an extension of
`prefer_remote` and not a silent fallback path.

- **No automatic client fallback.** A busy coordinator queues with a deadline;
  an unavailable or incompatible coordinator gives an actionable error. Return
  compiler errors as build failures. A disconnect must never start a client
  build. Existing wrapper modes retain their current fallback behavior.
- **An explicit build environment.** Start with Windows x64 MSVC on both ends.
  Use the selected toolchain, target, SDK, native tools and approved environment
  on the coordinator. A project that requires an undeclared external path or
  machine-specific resource needs configuration or a clear failure. Do not
  assume matching Rust versions alone make two environments equivalent.
- **An explicit transfer boundary.** Reuse authenticated farm transport (mutual
  TLS 1.3). Transfer only approved workspace inputs. Honor `local_only` and
  `sensitive` policies for snapshots and derived state; reject a build if its
  persistence requirements conflict. Do not copy home directories, credentials
  or the whole client environment. Farm membership alone does not opt a peer in
  to hosting a Cargo process tree.

## Delivery order

The milestones are ordered by dependency. Milestones 1–5 establish one complete
remote build and make it usable; milestone 6 is an optional throughput
optimization, and milestone 7 is a later editor integration. Delivery requires
passing the gate for each milestone.

### 1. Validate the coordinator and build environment

**Status: Done. Gate verified 2026-12-13.** The Acer submitted `remote check`
to a temporary Legion coordinator with Remote Build disabled, then to an
enabled coordinator with a mismatched client environment pin. An approved input
was deliberately missing: both commands reported the specific refusal before
trying to read it, started no client children and left no remote build directory.
The `tests/remote_build.rs` loopback test also passed for an unavailable peer
and an older authenticated peer that received only the capability probe.

All seven `remote_coordinator::tests` passed on the Legion. The process-tree
test exercised the coordinator runner's cancellation and deadline paths with a
live child and descendant, verifying both exited while an unrelated process
survived. The queue tests also verified slot release and deadline handling.

Before transferring project data or starting Cargo, negotiate an explicit
Remote Build capability and verify that the selected coordinator can provide
the requested toolchain, target, SDK, native tools, and approved environment.
Define refusal behavior and coordinator ownership of deadlines, cancellation,
and child-process cleanup. Start with Windows x64 MSVC on both ends.

**Gate:** incompatible, unavailable, or non-opted-in peers are refused before
workspace transfer or process start, with an actionable client error. Verify
that cancellation and timeout terminate only coordinator-owned processes.

### 2. One client, one coordinator, one complete build

**Status: Done.** The physical two-machine gate passed on 2026-12-13.

**Physical run:** The Acer submitted a fixture whose executable prints a value
set by `build.rs`. A temporary profile-1 coordinator on the Legion ran Rust
1.100.0 for Windows x64 MSVC. The authenticated Crabfarm session used an SSH
port forward over Tailscale; the installed farm daemon remained online.

| Acer command | Result | CLI CPU time | CLI peak working set |
| --- | --- | ---: | ---: |
| `remote --peer legion-5-pro check` | Exit 0 | 46.88 ms | 9.23 MiB |
| `remote --peer legion-5-pro build --release` | Exit 0; returned binary matched a direct Legion build in stdout and exit code | 31.25 ms | 9.77 MiB |
| `check` after a syntax error | Exit 101; diagnostic named the Acer's `src/main.rs:2:9` | 0 ms recorded | 9.22 MiB |
| `check` against the older installed daemon | Exit 1 during negotiation, before source transfer | 125 ms | 8.99 MiB |

For each invocation the client was started suspended in a Windows Job Object
before execution. Lifetime accounting counted only the CLI: zero children,
including short-lived build tools. Resource figures cover that CLI invocation
only; they exclude the SSH tunnel and existing daemon. The full CCM workspace
and whole-client measurements remain part of product acceptance below.

`tests/remote_build.rs` exercises the real CLI and coordinator over authenticated
loopback on one Windows host. It compares the returned program's output and exit
status with a direct build, checks the local syntax-error location, exercises
offline and simulated older peers, and counts client process starts on each run.

- [x] Route the explicit CLI command before any local Cargo launch. Syntax:
  `crabfarm remote --peer legion-5-pro build --release`.
- [x] Negotiate support before transferring a bounded snapshot of a self-contained
  workspace, including approved uncommitted and new files.
- [x] Run `check` or `build` on the coordinator from the requested workspace-relative
  directory. Keep timeouts and cancellation of the process tree on the coordinator.
- [x] Stream diagnostics with client source paths, propagate Cargo's exit status,
  and return the requested binary.

**Gate:** build and check a fixture with a build script on two machines; run the
returned executable and compare it with a direct build on the coordinator.
Introduce a syntax error and verify the local file/line and failing exit code.
Repeat with an offline or older peer. Trace client process starts throughout:
zero build tools in both success and failure cases.

### 3. Make the edit–build loop incremental

**Status: Done. Gate verified 2026-12-13** with the real Windows x64 MSVC CLI
and an isolated coordinator over authenticated loopback (`tests/remote_build.rs`,
Rust 1.100.0). The coordinator and client used throwaway homes and identities.

| Scenario | Observed result |
| --- | --- |
| Unchanged release build | 0 source blobs / 0 bytes; Cargo reported `Fresh sample`. |
| Edit `app/message.txt` | 1 source blob / 11 bytes; the returned program printed `second edit`, matching a direct build. |
| Delete an approved file and remove its list entry | 0 source bytes; `app/obsolete.txt` disappeared from the coordinator workspace. |
| Disconnect after uploading content, before Run | The old message and source remained. A second session for the same worktree waited, then requested the uncommitted blob again; the next build was fresh. |
| Concurrent independent roots | Two build scripts reached a barrier simultaneously in distinct coordinator directories with independent `output/debug/build` trees. Each returned program printed its own worktree's message. |

Windows Job Object lifetime accounting counted one process (the CLI itself)
for every `remote` command, including syntax-error and peer-refusal cases.
The interrupted-sync probe used the authenticated protocol directly. These are
loopback correctness results, not physical Acer/Legion performance measurements.
Retention tests also cover age and byte-budget eviction, active workspace
protection and repeated-digest manifest limits. The dependency-download cache
is private, but the current offline profile has no registry-download gate.
See [retention and cleanup limits](DESIGN.md#retained-remote-build-profile-2).

Give each client/worktree a stable, private workspace on the coordinator. Apply
adds, edits and deletes as one snapshot before Cargo starts; retain the remote
`target/`, Cargo fingerprints, incremental state and dependency downloads.
Use content-addressed transfer for missing file contents. Serialize updates and
builds of the same workspace; define storage limits, retention and cleanup.

**Gate:** a no-change rebuild sends no source contents and Cargo reports fresh
outputs. A one-file edit transfers only missing content and changes the expected
result. Test deletions, interrupted sync and two worktrees building concurrently:
no stale files, partial snapshots or shared writable target directories.

### 4. Support everyday Cargo workflows

**Status: Done.** The physical Acer-to-Legion functional gate passed on
2026-12-14. See the [SSH validation runbook and results](LEGION-SSH-VALIDATION.md),
including the interrupted artifact delivery and successful retry.

**Windows x64 MSVC loopback evidence** (`cargo test --locked -p crabfarm
--test remote_build`, profiles 3/4; set `CRABFARM_TEST_REGISTRY=1` for live
crates.io access). The fixture uses throwaway farm identities and counts one
process per CLI invocation with Windows Job Object lifetime accounting.

| Gate | Observed result |
| --- | --- |
| Debug and release | Direct Cargo and returned programs agreed. The debug executable loaded its selected C++ DLL and compared the result with an approved sibling proc macro. Undeclared sibling traversal failed. |
| Symbols | The returned PDB contained the absolute client `app/src/main.rs` path. This checks the source record, not interactive debugger stepping. |
| Diagnostics | Direct and remote failing tests reported `intentional failure` and exit 101. A denied `clippy::eq_op` matched Cargo JSON diagnostic text and exit 101. Short syntax errors retained client file and line. |
| Cancellation and reconnect | Separate authenticated connections recovered Running, Cancelled and Finished(0) by ID. Cancellation interrupted a live test. Closing after a valid output frame before Exit left the previous executable untouched. |
| Registry | The gate rejects unapproved dependencies and missing lock approval. The live probe checks private coordinator cache creation and `Fresh itoa` on repeat. |

See [Cargo workflows](DESIGN.md#cargo-workflows-profiles-3-disposable-and-4-retained)
for limits on paths, downloads, status lifetime and publication.

Cover debug and release builds, native C/C++ dependencies, proc macros,
approved external path dependencies, `cargo test` and `cargo clippy`. Keep
registry access, generated files, test execution and compiler intermediates on
the coordinator. Stream human and Cargo JSON diagnostics; deliver only selected
outputs, including requested symbols and required runtime files. Stage and
verify downloads before reporting success. Track builds by ID so reconnecting
can recover their status without launching a duplicate.

**Gate:** compare outputs, diagnostics and exit codes with direct Cargo runs in
the declared environment, including a failing test and a denied Clippy lint.
Exercise cancellation and interrupted downloads. Check that the returned binary
runs with its declared dependencies and requested symbols resolve client source.

### 5. Route ordinary Cargo commands

**Status: Done.** The physical Acer-to-Legion gate passed on 2026-12-14 over
the SSH tunnel. Evidence: `O:/CodingCache/crabfarm-validation/m5-20261214-134756`.
The test used revision `8c0257f178921ecccf9d8cee285ed1c772a88064`, Rust
1.100.0, Windows x64 MSVC, and an isolated Rust fixture with temporary farm
homes. Windows Job Object lifetime accounting recorded one process per Cargo
invocation (the dispatcher only), including rejected commands and coordinator
loss.

| Physical check | Result |
| --- | --- |
| Cold and warm `cargo build` | Passed; 2.437 s and 0.969 s. Warm build sent zero source blobs. |
| `cargo check`, `cargo test`, and `cargo clippy` | Passed; 0.985 s, 1.140 s, and 1.094 s. |
| Single-file edit and rebuild | Passed; 1.219 s. Returned executable changed its output from `42` to `43`. |
| Deliberate compiler error | Failed as expected; diagnostic identified the Acer fixture source and line 2. |
| Unsupported `run`, `--features`, and test-filter invocations | All refused visibly, without local fallback. |
| Coordinator loss | Failed visibly without local retry. |

The physical run covers an isolated Rust fixture, not the separate full CCM
product-acceptance gate.

- [x] Select Remote Build with `crabfarm route remote --peer NAME` or the
  desktop repository controls. Report coordinator, waiting, execution and refusal.
- [x] Windows x64 MSVC loopback gate: `tests/remote_build.rs` runs all four
  actions through the dispatcher with no underlying Cargo and checks kernel
  lifetime process counts. `tests/route_dispatch.rs` covers refusals, wrapper
  routing, bypass and unregistered repositories.

Let a repository opt into Remote Build in the dispatcher and desktop settings.
Dispatch supported commands before starting real Cargo. Show the coordinator,
queue state and reason for any refusal; distinguish this mode from *Prefer
remote*, which permits client-side compilation.

**Gate:** ordinary `cargo build`, `check`, `test` and `clippy` in an opted-in
worktree meet the same zero-local-build-process contract as the explicit CLI.
An unsupported build invocation is visible rather than silently run locally.
Verify existing routing in repositories that have not opted in.

### 6. Use additional farm machines from the coordinator

**Status: Windows loopback passed; physical acceptance pending.** The
`tests/remote_build.rs` fixture verified cold and warm selection, a successful
worker result on a release check and zero CLI children. The three-machine
disconnect and timing comparison remain open. See
[coordinator selection and workers](DESIGN.md#coordinator-selection-and-workers-profile-5)
for profile 5 and `--peer auto` configuration.

Let the coordinator use the existing rustc wrapper for compatible jobs. Prefer
a coordinator with the right toolchain and warm workspace when selecting one
automatically. Exclude the requesting client from worker placement for its build.

**Gate:** with three machines, verify worker participation and disconnect the
worker mid-build. Eligible work may retry on the coordinator; none lands on the
client. Compare cold and warm timings with the single-coordinator baseline.

### 7. Extend offloading to the IDE

After CLI workflows are reliable, route editor checks and investigate hosting
rust-analyzer, proc-macro expansion and indexing beside the remote workspace.
Measure editor resource use separately: a fully remote Cargo build alone does
not remove local language-server costs.

**Gate:** an edit produces diagnostics and working source navigation in the
local editor. Verify where indexing and compiler processes actually run.

## Product acceptance: Acer submits, Legion builds

Use the [CCM workspace and physical farm](FIELD-NOTES-CCM.md) for the end-to-end
decision. Record the revision, toolchain, profile and machine configuration;
compare against direct Cargo on the Legion. Exercise a clean build, no-change
rebuild, single-file edit, deliberate compiler error and coordinator loss.

1. Trace build-related process creation on the Acer, including short-lived
   children. Require **zero local Cargo, rustc, linker, build-script, native
   compiler and test processes** throughout. Farm counters alone miss processes
   outside the wrapper.
2. Verify the requested artifact runs, diagnostics point to the edited checkout,
   and failure reaches the caller without a local retry.
3. Record client CPU time and peak memory (CLI and daemon), wall time, bytes
   transferred and local disk growth per scenario. Separate synchronization
   from time spent waiting for the coordinator. Use the measurements to set a
   client resource budget; loopback timings cannot establish laptop savings.
