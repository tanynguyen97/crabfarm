# crabfarm design

crabfarm spreads `rustc` work from one machine over a peer-to-peer **farm** of machines (Windows, macOS, Linux, mixed). The root application provides the `crabfarm`, `crabfarmd` and `cargo-crabfarm` binaries, with an optional desktop companion. Every machine runs the same **node**; any node both submits jobs and runs jobs for others.

Status of this document: v1 design, 2026-11-19. Phases are marked **P1** (first working version: Windows to Windows), **P2** (cross-OS jobs without proc macros, result cache, live status), **P3** (cross-OS proc macros). Everything marked P1 is the acceptance target of the first build round.

## Peer protocol compatibility

Protocol 15 nodes interoperate with audited peer protocols 12 through 15, in
both connection directions. The current wire version remains 15. This is an
explicit supported range, not an assumption that every older or future version
is safe. Protocol 12 is the baseline for the current result-ownership and
diagnostic execution contracts; older versions remain available only through
the restricted read-only IPC observer described below.

Inbound mutually authenticated TLS connections validate the Hello's node ID
against its certificate and reply using the caller's supported protocol. For
outbound connections, a legacy server may reject the initial current-version
Hello. Only its exact historical protocol-mismatch Error, received over
farm-authenticated TLS and naming a supported lower protocol, permits one fresh
connection at that version. The certificate identity must remain unchanged.
Unknown versions, arbitrary errors, unauthenticated discovery hints and malformed
frames never authorize a downgrade. Existing timeouts, frame limits and TLS 1.3
requirements remain in force; the retry is bounded to one attempt.

The negotiated codec stays with both halves of a split link. Protocols 12–14
use their original JobRequest and DiagnosticJob layouts; the current node
explicitly supplies an absent link profile when reading those jobs. Ordinary
jobs are encoded without the protocol-15 field when talking to these peers.
A job with a required MSVC link profile is never downgraded: sending fails before
queuing it and the existing counted local fallback applies. Other compiler
eligibility differences may also cause an older peer to refuse a job, which
retains the same fallback behavior. Cache queries, replay bindings, status,
reservations, cancellation, timings and dial-back retain their audited layouts.
Frame decoders reject trailing data as well as truncated/malformed messages.

Local compiler-wrapper IPC still requires matching versions: its publication,
artifact-tracking and admission contracts are separate from peer execution.
The private status/activity observer retains its protocol-7 through -15 support.
New protocol changes must audit these contracts and legacy fixtures rather than
merely widening the supported range or silently dropping required fields.

## Explicit Remote Build (Windows x64 MSVC, profile 1)

**Machines > Test Remote Build** submits a built-in dependency-free Cargo binary
to the selected online Windows x64 MSVC peer using the ephemeral profile. It
checks delivery of the executable and discards it without writing or running it.
The test has a three-minute deadline and displays the last result per peer.
It sends no repository files and does not grant workspace approval or change routing.

From an approved workspace root or member directory, use `crabfarm remote --peer
legion-5-pro check` or `crabfarm remote --peer legion-5-pro build --release --bin app`.
This CLI reads farm identity and the peer book directly. It never launches a
subprocess, probes a local toolchain, starts a local daemon, or retries locally.
`crabfarm cargo`, ordinary Cargo dispatch and wrapper fallback remain separate.

**Coordinator opt-in:** on the coordinator machine, use **Settings > Builds >
Remote Build hosting** in the companion UI, or set `remote_build = true` in
its `config.toml`. This is the only hosting opt-in and defaults to false.
It permits retained workspaces, crates.io downloads and worker delegation when
the client workspace and profile prerequisites allow them. The former coordinator
keys `remote_build_retain`, `remote_build_registry` and `remote_build_workers`
are ignored, even if explicitly false. On startup or settings reload, the node
removes those obsolete top-level keys from a writable `config.toml` without
changing `remote_build`, client workspace approvals or other settings. Set
`remote_build = false` before upgrading a coordinator if this broader
permission is not acceptable. If you downgrade, restore any old flags you
still need from a backup.
**Apply** saves and reloads the flag on a running node; a stopped node uses it on
its next start. The UI confirms the saved flag against the active value; a missing
report on an older node remains unknown. Disabling hosting refuses new and waiting
admissions without stopping running Cargo processes, rejects sessions still uploading
when they reach the pre-build policy check, and lets the node clean up inactive
retained workspaces. Hosting allows trusted farm members to run Cargo
**and arbitrary build-script code as the node's OS account**. The temporary directory and process
tree are for isolation between builds and cleanup, not a security sandbox. Use a
dedicated account for this role. Profile 1 requires installed Rust 1.100.0 for
`x86_64-pc-windows-msvc`, the toolchain's direct Cargo/rustc and bundled rust-lld,
and a discoverable x64 MSVC/Windows SDK library installation. No auto-install.

**Client approval:** add an exact file list in the client's machine `config.toml`,
outside the submitted project. For example:

```toml
[[remote_workspaces]]
root = 'C:\work\demo'
files = ['Cargo.toml', 'Cargo.lock', 'app/Cargo.toml', 'app/build.rs',
         'app/src/main.rs', 'app/message.txt']
# environment = '<approved 64-character lowercase installation fingerprint>'
```

The file list defines the build inputs. It reads current contents, independent of
Git status: include new and edited files needed by the build and remove deleted
entries. No recursive checkout scan, home directory copy, Cargo config, client
environment forwarding, or Git/Cargo invocation. Protected `local_only` **or**
`sensitive` inputs refuse the whole build. Use a single non-overlapping absolute
workspace root, portable ASCII relative file names with `/`, no dot-prefixed
components, `target`, device paths, links or reparse points. The initial manifest
subset supports standalone packages, literal workspace members and in-tree path
dependencies. Registry/Git dependencies, external path dependencies and other
unsupported manifest keys are refused. Build scripts must be self-contained.
The declared profile, not the client's ambient Cargo/Rustup configuration, defines
the build. Run builds needing a different environment through another workflow.

**Session order:** resolve a unique known peer name or full node ID and connect
directly using mutual TLS 1.3. Check the certificate ID (and certificate name
for name-based selection), authenticated Hello protocol and host triple. Optional
appended protocol-15 frames on this dedicated connection leave existing frames
unchanged. A capability probe carries only a profile number. The coordinator
checks opt-in, queues at most 30 seconds for one of its two complete-build slots, and
verifies the toolchain, linker and native library roots. Ready binds the profile
and installation fingerprint. Pin `environment` to require an exact match;
otherwise the selected peer's verified profile-1 installation is accepted. An
old peer closing this probe, a busy/offline peer, or a mismatched profile fails
the command before any workspace files are sent.

Both ends bound a snapshot to 8,192 files, 4 MiB per file and 32 MiB total.
By default, the client requests ephemeral profile 1:
The coordinator validates it before materializing it in a fresh job directory.
It runs offline Cargo with two jobs, a fresh Cargo home, target directory and
temp directory, verified linker environment, and no rustc wrapper. Working
directory is relative to the approved root. The coordinator owns the session
deadline (`job_timeout_min`, clamped to 1–60 minutes); disconnect, cancellation
or shutdown terminates its private Windows Job Object and drains/reaps the
owned tree. The job directory is removed or handed to the node's cleanup worker.
The coordinator keeps canonical workspace paths for internal file handling, but
passes ordinary drive paths to Cargo and its native tools for the working
directory, Cargo home, target and temp directories. Use a short coordinator data
directory if native tools hit Windows path-length limits.

Cargo's short diagnostics stream to the client. Known workspace source locations
are rendered against the client root; command status is Cargo's exit code after
a completed execution. `check` returns no file. `build` selects `--bin NAME`,
or the package's `default-run`/name; specify `--bin` at a virtual workspace root.
Only that executable (at most 32 MiB) is returned. After checking the BLAKE3
digest and receiving success, the client stages and renames it into
`<root>/target/{debug,release}/NAME.exe`. No target cache, symbols or DLL delivery
in this profile. A transport or publication failure reports an error.

### Retained Remote Build (profile 2)

For incremental builds, set `retain = true` in the client's approved
`[[remote_workspaces]]` entry and `remote_build = true` on the coordinator.
Both sides must allow `retain_blobs` and `cache_worktrees`; the coordinator also
requires positive `cache_max_gb`. Existing approvals continue to request profile 1.
A retained request to a profile-1-only peer or a retention-disabled coordinator
fails at negotiation. File approval, protected paths, optional environment pin,
offline toolchain, deadline and artifact rules are the same as profile 1.

After Ready, the CLI sends the hash of the canonical root and a manifest of
approved paths, BLAKE3 hashes and lengths. A coordinator directory is keyed by
the certificate-bound client ID, root hash and verified environment fingerprint.
It requests only unique contents absent from that directory's verified blob set.
The CLI reads and hashes the full approved input set even on a warm hit. Its
reported source bytes exclude manifest, protocol, diagnostics and artifact traffic.
Nothing is fetched from the client's Cargo home or a farm-wide content cache.

A lease serializes sync through Cargo exit and binary delivery. Coordinators
admit up to two complete builds, with a 30-second wait for a slot or a
busy workspace. Only a complete, validated Run publishes source. The coordinator
stages precisely the manifest, preserves matching input mtimes, then renames the
old and staged directories under the lease. A later apply recovers an interrupted
rename before starting Cargo. Atomicity is with respect to build sessions, not
arbitrary OS observers or power-loss durability. Extra files generated in the
source tree are discarded on the next apply. Cargo home, target, fingerprints
and incremental outputs stay private to that worktree. Changing the approved
path set clears its target conservatively (build scripts can discover files).
The offline profile still admits only in-tree path dependencies; no registry
download workflow is claimed. Use the same trusted dedicated OS account as for
profile 1; private directories and process ownership are not a code sandbox.

`<node home>/remote-workspaces/` is created owner-only, including inherited
permissions for Cargo output. Cleanup scans at startup, after a retained session,
on retention-policy changes and every ten minutes. It keeps up to 16 recently
used workspaces for up to three days, newest first, within a **separate** byte
budget of `min(cache_max_gb, 4)` GiB. Active leases are skipped. This bounds
retained state after cleanup, not peak disk consumption of running build scripts.
Disabling coordinator retention evicts idle workspaces; an admitted build may
finish before its state is reclaimed. Client approval changes affect future
submissions; to erase previous state immediately, stop that coordinator and
remove its `remote-workspaces` directory. Do not remove an active workspace.

### Coordinator selection and workers (profile 5)

For `crabfarm remote --peer auto check` (or another build action), add
`coordinators = ["builder-a", "builder-b"]` to the approved `[[remote_workspaces]]`
entry. Use 1–8 names or full node IDs. Each candidate has ten seconds for
authenticated admission, toolchain, environment pin and registry policy checks.
Candidates receive a worktree hash before selection. The first compatible peer
with an existing output directory for this client, root and environment wins;
otherwise the first compatible peer wins. This is an affinity hint, not a
freshness guarantee. Only the selected session receives the snapshot. Use the
reported peer for status and cancellation. Explicit selections skip affinity.

Separately, set `workers = true` alongside `retain = true` in the workspace
approval to permit eligible compiler inputs to reach other trusted farm members.
The coordinator must enable hosting and have a
matching `crabfarm.exe` beside the daemon. Profile 5 uses that wrapper and the
coordinator's scheduling settings (`prefer_remote = true` favors workers).
The node resolves the wrapper's build ID to the authenticated requesting node
and excludes it from both scheduling passes and retries. Jobs bypass result
caching and request no worker retention. Ineligible jobs and failed worker
attempts use the coordinator. Profile 5 disables rustc incremental compilation
so workspace crates can be delegated. Cargo still reuses fresh outputs.

### Cargo workflows (profiles 3 disposable and 4 retained)

The current CLI negotiates these profiles before uploading. Profiles 1 and 2
remain available to older clients. New frames append to the protocol enum;
older coordinators must be upgraded. Approval, environment pin, retention,
snapshot limits, owned process tree and no-client-build rules still apply.

```text
crabfarm remote --peer NAME check|test|clippy [--release] [--bin NAME] [--json]
crabfarm remote --peer NAME build [--release] [--bin NAME] [--symbols] [--runtime native.dll]
crabfarm remote --peer NAME status|cancel ID
```

The coordinator runs direct Cargo, including build scripts, proc macros, tests
and installed Clippy, with MSVC x64 tools and discovered INCLUDE directories.
The existing installation pin covers Rust binaries, linker and library profile,
not native headers or all native tool versions. Short human diagnostics use
client paths for known workspace files. `--json` forwards Cargo stdout verbatim
by line (including coordinator paths and any non-JSON test output); stderr
remains separate. This does not install or run tools on the client.

Optional `external_files = ['shared/Cargo.toml', 'shared/src/lib.rs']` in the
workspace approval lists exact paths **relative to the project's parent**.
The snapshot mirrors only the approved project and sibling files. Manifests
may use relative paths within this layout. Protected paths and link restrictions
apply to both sets. Absolute dependencies and traversal above the layout fail.

Cargo runs offline unless the workspace explicitly sets `registry = true`
and the coordinator has hosting enabled. Include
the root Cargo.lock in approved files. Cargo uses `--locked`, a private Cargo
home and checksummed crates.io dependencies only; no git, custom registry,
credential or client cache forwarding. This controls Cargo options, not network
access by arbitrary trusted build scripts or tests.

Only build requests return files. Repeat `--runtime` for up to four named DLLs
placed beside the binary by the project. `--symbols` explicitly sends the local
source root (parent for siblings), enables Rust debug info and remaps source
prefixes for the PDB. Each file is limited to 32 MiB (up to 192 MiB across six
files). The client verifies the
ordered selection and BLAKE3 digests, waits for success, stages and rereads all
files, then renames each into the client profile directory, executable last.
An interrupted transfer publishes nothing. Renames are individually atomic;
a local publication error may leave some sidecars updated and fails the CLI.

The node assigns a random ID before launching Cargo. Status and cancellation
are separate authenticated requests restricted to the submitting identity.
The node holds up to 256 records in memory, evicting oldest completed entries.
Cancel requests signal the owned process tree; query again for terminal state.
Disconnect during execution interrupts the build. Finished(code) records Cargo
exit, not download success. Reconnection neither replays outputs nor launches
another build. Node restart clears history.

## Crate architecture

The project is a nine-crate workspace: the existing `crabfarm` application and
`crabfarm-ui` companion, plus `crabfarm-protocol`, `crabfarm-platform`,
`crabfarm-compiler`, `crabfarm-storage`, `crabfarm-net`, `crabfarm-node` and
`crabfarm-management`. The extraction is complete, without changing
wire encodings, persistent formats, executable names or compilation policy.

`crabfarm-protocol` owns canonical wire definitions in
`crates/crabfarm-protocol/src/proto.rs`, alongside portable path validation and
sandbox mapping in `paths.rs`. These stay together because `ClientPath` and its
inherent methods must belong to the same crate. The root library re-exports its
existing `proto` and `paths` modules, preserving type identity and existing users.
The extraction preserved the wire version at the time. Default workspace members include the root
application and all seven backend libraries. `crabfarm-platform` owns
configuration, secure files, process trees, registry and explicit PATH operations,
and explicit file-manager actions for a user-chosen directory.
The automatic-toolchain default is owned by configuration, avoiding a dependency
from configuration into toolchain execution. Root module imports remain available.
`crabfarm-compiler` owns classification, guards, rewriting, input collection,
toolchains and environment dependency tracking. `crabfarm-storage` owns encrypted
blobs, compile-cache entries and the dependency graph; neither depends on the node.
Operational build modes and proc-macro policies have canonical types in
`crabfarm-protocol::status`; configuration re-exports those same types.
`ReportedSettings` and `Capabilities` own the operational status schema. The
existing `FarmStatus` counter envelope remains the wire adapter, preserving
protocol 17 and the audited older read-only observation schemas. Metrics remain
extensible; settings and capability keys are encoded and decoded centrally.
Missing, invalid or duplicate operational fields remain unknown and cannot
confirm a live settings Apply. Settings encoding replaces any duplicate metric
key of the same name so a current node reports each operational value once. The
node uses one runtime settings snapshot for both the capacity fields and the
settings counters in an IPC status reply.

`crabfarm-net` owns farm identity, discovery, mutual TLS, framing, authenticated
local IPC and connection lifecycle. Identity and transport stay in the same crate
because joining and certificate verification use each other.
`crabfarm-node` owns the tightly coupled scheduler, submitter, executor, sandbox
execution and activity persistence. Shared artifact helpers live in the compiler
layer, and the Cargo/IPC concurrency invariant lives below both in protocol.
Submission implementation is split by responsibility under
`crates/crabfarm-node/src/submitter/`: `preparation` collects and hashes inputs,
`planning` selects peers and accounts for pending reservations, `connection`
opens authenticated links and tracks reachability, `cache` owns cache policy,
lookup and storage, `outputs` validates and stages artifacts, and `remote`
drives the job/replay protocol and bounded transfers. `submitter.rs` retains
wrapper IPC, submission/local-fallback orchestration and job-lifetime accounting.
The private IPC session router dispatches each authenticated frame independently:
short administrative requests can repeat or precede a compiler request, while a
compiler request owns the connection through its job lifecycle and then closes it.
A machine test takes ownership of the connection; shutdown, unexpected frames and
failed replies close it. Authentication remains in the IPC listener.
The blocking input-preparation worker receives a context containing only its
input policy, data-home path, dependency graph, hash cache and installed link
compiler metadata. It cannot access node transport, admission, activity,
toolchain lifecycle or shutdown. Peer upload estimates are computed by the peer
registry alongside placement and reservation accounting. Persistence uses a
separate context containing only the data-home path, graph and hash cache; the
node retains task and shutdown ownership.
These are private implementation modules with adjacent unit tests; existing
public submitter paths remain re-exports, with no wire or behavior changes.
Daemon implementation is likewise divided under `crabfarm-node/src/node/`:
`admission` owns connection caps and flood-log suppression, `peers` owns peer
state and reachability transitions, `cache` owns bounded control-channel cache
queries, and `status` owns snapshots, counters and serving-slot accounting.
The shared node owns an opaque peer registry rather than exposing its peer map:
gossip, status, connection, cache and scheduling code use focused snapshots and
transitions. Control connections, pending reservations, probes and cache waiters
retain drop-based cleanup; gossip still acquires the peer book before the peer
registry, and registry snapshots release their lock before network operations.
`dialing`, `control` and `listeners` separate outbound connection attempts,
authenticated gossip sessions and inbound authentication/request dispatch.
`maintenance` owns persistence and housekeeping, `logging` owns tracing sinks,
and `runtime` owns startup and orderly shutdown. `node.rs` retains shared node
state and compatibility re-exports; private cross-module methods are scoped to
the node module, with unchanged admission, cancellation and shutdown behavior.
The compiler's `toolchain.rs` retains registry and install orchestration;
`toolchain/validation.rs` owns peer-request validation, `process.rs` owns bounded
child helpers, `scan.rs` owns installed-toolchain discovery and its query cache,
and `auto.rs` owns auto-install persistence and removable-toolchain ownership.
Existing public toolchain API paths remain unchanged. These splits introduce
no new dependencies, wire messages, persistent formats or compilation policy.
`crabfarm-management` owns authenticated status/activity clients, diagnostics,
configuration editing, routing, updates and explicit startup operations. It and
the node runtime have no dependency on each other. Data-directory locking lives
in platform and reported reachability in protocol; daemon execution stays in node.
Within management, `doctor.rs` retains normal diagnosis and explicit repairs;
`doctor/dump.rs` owns diagnostic dump data and command orchestration, with
bounded read-only collection in `dump/collect.rs` and pure presentation in
`dump/render.rs`. Existing `doctor` API paths are preserved through re-exports.
Large implementation modules also delegate along responsibility boundaries:

- The compiler's `rustc_args/parser.rs` owns the shared flag grammar and
  allow-lists. `rustc_args/semantic.rs` interprets individual emit, crate-type,
  target and codegen values without deciding policy or rewriting their spellings;
  `classify.rs` plans remote candidates and outputs.
  `guard/arguments.rs`, `guard/environment.rs` and `guard/limits.rs` separately
  validate compiler arguments, forwarded variables and input/collision limits;
  `guard.rs` composes those checks using the existing peer policy. The peer
  independently validates untrusted arguments; shared interpretation does not
  replace its stricter path, incremental and host checks.
- The node's `exec.rs` retains execution contracts. `exec/sandbox.rs` owns path
  validation, active-job ownership and cleanup; `command.rs` maps compiler and
  linker arguments; `outputs.rs` bounds diagnostics and validates/re-writes
  artifacts; `process.rs` materializes inputs and runs the timed, cancellable job.
- The network's `farm.rs` retains the identity contract and shared primitives.
  `farm/certificates.rs`, `identity.rs`, `invites.rs` and `joining.rs` own
  certificate validation/issuance, identity persistence, single-use invitations
  and authenticated join exchanges respectively.
- Storage's `ccache.rs` owns encrypted entries and store operations, delegating
  canonical invocation hashing and dependency coverage to `ccache/key.rs`,
  location/accounting/clearing to `location.rs`, and local artifact collection
  to `outputs.rs`.
- Management's `status.rs` retains one-shot commands. Its `status/client.rs`
  samples authenticated IPC, `session.rs` computes deltas/rates, `render.rs`
  formats frames, `terminal.rs` restores console state, and `watch.rs` drives
  polling over an injected source. `doctor/diagnosis.rs` produces pure findings
  and `gather.rs` collects read-only facts; `doctor.rs` orchestrates explicit
  repairs. `enable/project.rs` locates projects/configs and `document.rs`
  preserves TOML layout while `enable.rs` applies enable/disable policy.
  `update/release.rs` validates versions/releases/checksums and `detection.rs`
  recognizes installer ownership; `update.rs` runs bounded downloads/installs.
- The application's `main/cli.rs` defines command arguments and `main/setup.rs`
  handles explicit setup workflows. `wrapper.rs` retains classification and
  local admission; `wrapper/environment.rs`, `toolchain.rs`, `capture.rs` and
  `submission.rs` own forwarding/learning, compiler identity, local diagnostic
  capture and the wrapper job exchange. These remain application code.
- The UI's `dashboard/view.rs` delegates page metadata to `view/pages.rs`,
  Settings sections and cache drafts to `dashboard/settings.rs`,
  project setup to `projects.rs`, pageable activity metadata to `activity.rs`,
  block rendering to `widgets.rs`,
  window/navigation/modal composition to `chrome.rs`, and canvas drawing to
  `canvas.rs`. These modules use typed actions and never call the backend.
  Settings controls carry hover tooltips for appearance defaults and persistence,
  input reuse, cache/capacity Apply semantics, scheduling and local cache clearing.
  Labels, current values, unavailable states, security warnings and destructive
  policy caveats stay visible in the page or confirmation dialog.

These private splits preserve existing public module paths through re-exports.
They add no dependencies or changes to behavior, wire encodings, stored formats,
security policy, cancellation, timeouts or fallback accounting.

The UI is a non-default workspace member and depends only on management (using
the existing `crabfarm` import alias). Its presentation-specific peer model stays
in the UI. The root lockfile governs all nine packages.

Supporting libraries do not depend on the root application. Management provides
local administration shared by CLI and UI through existing authenticated IPC and
the daemon executable, without depending on the node job engine. Presentation,
confirmation dialogs and polling/worker transport remain in the UI. Its non-default
membership keeps GUI dependencies out of ordinary CLI/node builds.
Preserving registry installation requires publishing
the extracted dependencies before the root package, at synchronized versions.

### Runtime and resource ownership

The node clears stale IPC discovery under its ownership lock before startup. It publishes a shutdown-only authenticated IPC endpoint under separate startup discovery files before the listener bind retry and the toolchain scan, so a stop request can cancel startup instead of waiting for it; every other request is refused there, `ipc.port` stays the readiness marker, and the full authenticated IPC listener replaces the startup endpoint when fallible initialization finishes, before launching the sampler, cache maintenance and peer discovery. Shutdown removes IPC discovery before draining tasks. Peer presence and its control sender are registered and removed together; dropping a control task or pending reservation releases its registry state.

The node tracks admitted async work and blocking filesystem/cache work. On
shutdown it closes admission, cancels connection and preparation scopes, and
waits for tracked work before final persistence and release of `node.lock`.
Graph traversal verifies a snapshot outside the graph lock; dependency stamps
are collected by tracked blocking work and applied only to the matching
producer generation. Periodic persistence writes snapshots without holding the
graph or hash-cache mutex during disk writes. Blob upload writes are tracked;
sandbox I/O uses blocking sections within the owned execution scope.
Process-owning execution futures observe shutdown through child cancellation
tokens and finish killing/reaping their recorded children and joining pipe
readers. Toolchain shutdown prevents new installs, kills only its recorded
rustup child, and joins install workers. Blocking work is not detached or
reported stopped merely because its async caller was cancelled; a slow OS
operation may exceed the CLI's 20-second stop wait, which then reports failure.
Explicit link close drains its writer for up to ten seconds, then aborts and
joins unfinished halves; dropping an unclosed link aborts both halves.

Sandbox retries use one node-owned worker, deduplicated by path, with at most
10,000 queued paths and 20 retry attempts per path (exponential delay capped at
30 seconds). Shutdown makes a final removal pass and joins the worker. A path
still locked or beyond the queue bound remains discoverable by the next startup
sweep and is reported without logging job contents.

Remote execution and replay use shared diagnostic limits: 1 MiB per line and
64 MiB per job, including per-message accounting so empty lines are bounded.
Executor pipe reads cannot allocate an unbounded newline-free line. Output
reads check metadata before allocation and cap the read against file growth;
executor-produced outputs are limited to 256 MiB cumulatively. Outbound frames
are sized before serialization allocation. Budget exhaustion rejects the remote
attempt and uses the existing counted local fallback, preserving artifact
ordering and discarding unaccepted diagnostics rather than printing them early.

CLI and UI share management operations for locked farm creation, join with a
30-second overall deadline and sanitized peer persistence, and address-validated
invitation issuance. A join validates the reply before staging the new identity
and sanitized peer book. The home lock serializes publication; `node.crt` is
published last as the commit marker. Ordinary publication failures undo files
placed by the attempt. After an interrupted publication, `farm leave` can move
any remaining partial identity aside. Presentation and post-setup startup remain caller policy:
CLI starts the node automatically; UI setup leaves it stopped until explicitly
started or the UI is opened again.
Management also owns explicit farm switching: validate the name, acquire the
node lock, move the old identity aside with `farm::leave`, then join under the
same lock and deadline. Invalid codes are parsed by the caller before switching.
A failed network join retains the backup without automatically restoring it.

| Package / location | Owns | Internal dependencies |
| --- | --- | --- |
| `crabfarm-protocol` / `crates/crabfarm-protocol` | Wire types, paths, reachability, concurrency limits | None |
| `crabfarm-platform` / `crates/crabfarm-platform` | Configuration, secure files, process trees, registry/PATH, file-manager launch, data-directory lock | Protocol |
| `crabfarm-compiler` / `crates/crabfarm-compiler` | rustc classification, guards, inputs, rewriting, toolchains, environment tracking, artifact helpers | Protocol, platform |
| `crabfarm-storage` / `crates/crabfarm-storage` | Encrypted blobs, compile cache, dependency graph | Protocol |
| `crabfarm-net` / `crates/crabfarm-net` | Farm identity, discovery, mutual TLS, framing, authenticated IPC | Protocol, platform |
| `crabfarm-node` / `crates/crabfarm-node` | Scheduling, submission, execution, sandboxing, activity persistence, daemon runtime | Protocol, platform, compiler, storage, net |
| `crabfarm-management` / `crates/crabfarm-management` | Status/activity clients, diagnostics, config editing, routing, updates, startup controls | Protocol, platform, compiler, storage, net |
| `crabfarm` / repository root | CLI and binary orchestration, compiler wrapper, compatibility facade | All seven libraries |
| `crabfarm-ui` / `ui` | Presentation, dialogs, polling, worker transport, tray | Management (aliased as `crabfarm`) |

Architecture checks inspect Cargo's runtime `CARGO_MANIFEST_DIR`, falling back
to the current directory when the test binary is run directly. They do not embed
the build checkout's path, so cached test binaries inspect the active checkout
after another worktree is removed.

Root `src/` compatibility modules re-export their owning libraries; they are not
parallel implementations. Architecture/version tests live in
`tests/workspace_architecture.rs`, with wire golden tests in
`crates/crabfarm-protocol/tests/protocol_compat.rs`; facade type identity remains
checked in root `tests/protocol_compat.rs`. Library integration tests live in
their owning package, while CLI/wrapper, binary-based end-to-end and workspace
checks remain at the root. Unit-test modules are external adjacent
`src/<module>/tests.rs` files, retaining private access through `mod tests`.
All nine package versions and exact internal dependency
requirements move together; the UI is never published. The release helper updates
all manifests and the root lockfile (see `docs/RELEASING.md`). This fork
distributes GitHub artifacts without crates.io or Pages workflows. Release CI
requires successful main-push CI for the exact tagged commit before building,
and explicitly builds and unit-tests the non-default UI member on all six native Windows, macOS and
Linux targets. Every archive includes the companion beside the three backend
executables (`.exe` on Windows). Linux runners install the native UI development
dependencies before compilation. The Unix installer copies the companion when
present and remains compatible with older backend-only archives. The macOS
companion ships as a standalone executable rather than an app bundle.
Release checkouts include the version tags used by the UI build-channel
classification. Windows CI and releases execute the UI subsystem integration
test; PR CI also builds/tests Linux and macOS UI. Known documentation-only PRs
skip compilation except for documents with tested examples; every main push
runs the full suite. The `CI required` aggregate validates all selected jobs.

Local affected-check gates batch workspace formatting using explicit package
selections before builds. Compiler commands remain package-scoped to preserve
dependency feature resolution and test coverage; UI compilation retains isolated
worktree output. Batching preserves the selected checks, fail-fast failures and
self-host compiler routing; it does not cache successful gates or skip tests.

## Desktop companion

Repositories is a top-level tab immediately after Machines; repository selection,
routing, checks and repair live there. Machine-wide controls live in Settings > Machine setup.
Management persists checked Git repositories in a private machine-home inventory,
deduplicated by canonical Git common directory, and imports existing CLI routing
registrations. Disabled entries remain remembered; unavailable paths are labeled
without silently changing their registrations. The inventory refreshes with status.
The folder picker comes first. Check & remember (or Enter with a path) runs
repository diagnostics; an empty path disables Check & remember. Saved
repositories can be filtered by registration or availability. Unavailable paths
retain their enabled/disabled status, and filtered actions use the original
inventory index. One shared list shows selectable names and absolute paths,
availability/routing badges and per-repository probe results. Actions expands
one row at a time, tracked by path across refreshes. Each available row also
offers **Remote Build…** outside Actions. It loads that path's routing status
and scrolls to the setup controls without running diagnostics or changing the route.
Choosing a coordinator starts the read-only check automatically. A failed check
can be retried; only an explicit **Apply Remote Build route** after a successful
check for the current worktree, peer and profile saves the change. Each row offers
Enable/Disable repository (with confirmation), Check only, Set up & repair and
both compile-test actions directly; there is no Select repository button or
Selected badge. Row actions bind the shared repository context to that row's
path before checking, repairing or opening a confirmation, so no separate
selection step is needed. Unavailable repositories cannot run row actions;
all row actions are disabled while foreground work is busy. Set up & repair has
the same dispatcher/PATH and repository-registration effects explained below.
Windows verbatim drive/UNC prefixes are normalized for display and the folder/selection
input only; canonical persisted identities are unchanged. Repository selection
and routing controls precede the saved inventory.
Inventory counts distinguish enabled registrations from unavailable locations;
disabled probe controls explain how to enable routing or select an existing path.
Each available enabled repository offers explicit confirmed Cargo checks
and a tiny no-std demo in a temporary detached, no-checkout Git worktree. Probes
use the companion `crabfarm cargo`, fresh temporary outputs, offline dependencies,
two Cargo jobs and a 120-second process-tree deadline. Repository checks are
locked and may execute trusted build scripts; demo probes need an existing HEAD.
Only the probe's generated worktree/output are cleaned up. They do not change
startup, routing or farm membership. Passed checks allow normal local fallback
and explicitly do not claim remote execution; Activity remains the routing record.
Raw compiler output is neither logged nor displayed. Last probe messages remain
per repository for the UI session, while the inventory survives app restarts.

The serial background worker completes requests in the order it accepted them. The UI tracks each request context in that order, so status and cache replies do not clear a queued foreground operation. Invitation replies are accepted only by the dialog generation that requested them.

Machines opens with a farm summary: connected remote peers, compatible remote
slots available to this machine, jobs this machine is serving and known offline
peers. Available slots use the same accepting/reachable/compiler-target checks as
Overview; capacity and serving counts show a dash until local status is available.
Invitations are offered to the farm owner; members get guidance to ask the owner.
Create/join, node-start and empty-farm guidance follow the observed farm state.
**Farm at a glance** shows a responsive farm map by default, with named machines,
roles and their connections to this machine above a shared peer-to-peer build lane.
It does not infer connections between remote peers. **Hide farm map** collapses it;
toggling it is local UI state and remains available during background operations.
Map tiles have equal heights, reserving two lines each for names, roles and
connection labels. Hovering a name shows it in full. Owner tiles use a soft accent
background and accent border for modest emphasis; owner role badges use the
selected accent. Members use secondary colors, and unknown roles stay neutral.
Cards use matching role borders; owner cards have a soft accent background.
Roles and connection/admission states are labeled as well as colored.
Each machine has a card with its name, identity/role, connection and work-admission
badges, host triple and capacity metrics. Serving/local slot counts have utilization
bars; local queue and delegated work stay separate. Unknown local slot limits show
a dash. This machine stays visible while stopped, with node and build-settings
actions. **Connection & toolchains** reveals each remote machine's node ID and
addresses even while offline, and its job connection and installed compilers and
targets when online. Offline peers retain their last-seen timestamp. Individual
cards (not map tiles) show the reported crabfarm package version. The local
node reports its own binary version and learns peer versions from authenticated
control handshakes, keeping the last reported version in memory while a peer is
offline. The existing IPC status counters carry this metadata as
`node_version.local.<version>` and `node_version.<node-id>.<version>`, with
value 1. Missing metadata displays as unavailable; the companion's own version
is not used as a substitute.
A farm host is
the member holding the invitation CA key; it is also a compilation node, not a
central scheduler. Remote roles are discovered on a dedicated authenticated
connection (`QueryMachineInfo` / `MachineInfo`) when a peer connects. While the
role remains unknown, incoming status updates retry discovery at most once every
30 seconds, with a 10-second request deadline. Duplicate control connections
share that retry limit; a fully disconnected peer clears its role and retry state.
A failed query never overwrites a known role. Role discovery uses its own retry
timing and does not read or change the job connection backoff. Optional role
messages stay off control connections so older peers retain their build/status
behavior. Roles are exposed in status counters as `farm_host.<node-id>` (0 or 1);
absent means unknown, including older peers and offline members. The local `farm_host` counter also signals diagnostic support.

Each remote card presents separate **This machine → peer** and **peer → this
machine** panels with **Run test** / **Test again** actions. A disabled direction
explains whether the local/remote node must start, nodes need updating, work must
resume on the destination, or a matching compiler/source host target is missing.
Busy UI operations disable test actions with a waiting hint; a running test shows
progress and its 90-second deadline. Independent last outcomes and elapsed times
remain visible for the current UI session/identity, including after disconnects.
If executing a machine test fails before a result is available, the UI ends its
running indicator and displays the existing retry message; underlying error
details are not exposed.
Passed results use success color; other outcomes use attention color and explicit
text. The shared test explanation follows the machine inventory. Tests run
on the background worker. Authenticated local IPC `RunMachineTest` selects one
peer and direction. Reverse uses a fresh mutually authenticated peer connection
with `RequestPeerTest`: its destination is always the authenticated requester,
never an arbitrary third node. Each source admits one test at a time, with a
90-second overall deadline and shutdown/requester-disconnect cancellation.
Normal direct/dial-back job connections, Reserve admission, sandbox validation,
input upload and the existing rustc executor are used. A fixed tiny no-std crate
compiles to metadata on the selected destination. The source must have an
installed compiler for its host target. The destination needs that compiler
release and commit hash, with the **source's** host target installed under it;
the destination's own host may differ. The UI evaluates the two directions
independently. Its Overview counts accepting, reachable peers with a compiler
and target match for this machine's host. The test does not use scheduler choice,
local fallback, cache replay or automatic toolchain installation.
A `DiagnosticJob` request requires the destination to resolve an installed
compiler/target without triggering the ordinary job resolver's installer.
Inputs/results are not retained. Success requires rustc Started, exactly one
expected bounded output with verified BLAKE3 and length, and exit zero. Outputs
are checked in memory, never applied to a project. Executor Activity records the
fixture as `crabfarm_machine_test`. Results contain only classified outcomes and
elapsed time, never raw diagnostics. Busy/unreachable, offline, paused,
incompatible, missing-toolchain, failed, timed-out and unsupported states remain
visible. Unsupported peers retain their existing build/control behavior.
These optional messages append protocol-9 tags without changing existing wire
encodings; older implementations close only the unsupported dedicated connection.


The desktop toolkit is **iced 0.14.0 with software-only rendering (tiny-skia)**,
following local comparisons with GPUI Kit and egui + Glow and owner authorization
to migrate. See [UI-TOOLKIT-DECISION.md](UI-TOOLKIT-DECISION.md) for historical
measurements, implementation choices and outstanding native acceptance checks.

The optional `ui/` crate builds `crabfarm-ui`, a Rust-only iced desktop
companion. Layout, interactions, presentation policy and background operations
are Rust; there is no HTML/CSS/JavaScript frontend, Tauri or WebView. It adds no
GUI dependencies to the CLI or node. `crabfarm ui` launches the sibling
`crabfarm-ui` executable detached from the
terminal, without inherited Windows handles. A missing companion reports an
installation hint. Before opening a window, the companion takes an OS-managed
exclusive file lock under `<home>/ui-instances`, keyed by its canonical executable
path (case-insensitive on Windows). Repeated/concurrent launches exit successfully
after leaving a coalesced `.open` file marker for the owner; its filtered transport
timer consumes the marker and restores/focuses the existing window, including
from the desktop tray. `crabfarm ui --quit` writes a `.quit` marker instead and
waits (bounded) until the owner releases the lock; the setup and uninstaller run
it before replacing or removing files, so a tray instance started by sign-in
startup cannot hold the installation folder. Opening the UI, including an
explicit tray restore or
repeat launch, requests a fresh status observation and starts the local companion
daemon if a farm identity exists and the node is stopped. The observation and
launch run on the background worker. A pending dialog or foreground operation
defers the check, and explicit node or membership actions cancel it. Each open
attempts at most one start; ordinary status polls never restart a stopped node.
The UI confirms readiness over authenticated IPC and reports failure or timeout.
Opening the UI does not change sign-in startup settings.
Locks release on exit or crash; lock files remain so competing launches always
lock the same file object. Updated UI restarts release ownership before relaunch.
Development UI instances may run independently per worktree or data home. The Windows
PowerShell lifecycle helper builds each UI and companion daemon in an external
directory keyed by the canonical worktree path; UI hook checks use that same
directory. UI compiler commands in the helper and affected gates use two Cargo
jobs per invocation to bound memory pressure across concurrent UI builds; compiler
wrappers and test coverage are unchanged. Each window/tray identifies its worktree. Start/status/stop are
serialized per worktree; stop targets only a recorded PID with matching start
time and executable, never process-name-wide termination, and leaves the node
running. Farm data is shared by default; an explicit process-local CRABFARM_HOME
selects a separate home. No automatic farm setup or persistent configuration
changes are introduced. Other worktrees' builds do not replace a running UI.
Iced is exact-pinned with default features disabled, tiny-skia, canvas, image
rendering without codecs, embedded Fira Sans, Tokio timers, advanced layout APIs
and X11/Wayland support. Wgpu is not enabled. A daemon opens one native window
and continues draining worker/tray events on a 100 ms subscription even while
hidden. Closing without a tray and explicit Quit return iced's exit task. Native
folder selection uses rfd.

The companion uses theme-aware read-only metadata and controls,
a narrow labeled navigation rail and distinct sections for each page's task.
The rail displays a 64-pixel RGBA rendering of the bundled `assets/logo.svg`
crab artwork beside the crabfarm name. Its body follows the selected main color
and light/dark palette, preserving folded shading, eyes, seedling and transparency.
Cool neutral light/dark surfaces, orange default accents, outlined navigation icons,
bundled Inter regular/medium/semibold typography and bordered section cards
establish visual hierarchy. Primary actions use the accent; inverse/destructive
actions are quieter outlined controls with explicit confirmation. Inputs,
dialogs and the status strip share presentation tokens; enabled text/control
colors meet 4.5:1 contrast, including hovered and pressed actions. Action groups
wrap within compact cards with consistent spacing between rows.
Slim, rounded scrollbars use the same theme tokens, leave tracks transparent
and hide non-overflowing rails. After scrolling a page more than 240 pixels, a
floating **Back to top** button appears at the lower right of the page; activating
it returns the page content to the top. Switching pages or Settings sections also
returns their content to the top; Settings keeps its heading and subtabs fixed.
Compact navigation keeps all four main links visible;
the running-jobs chart pairs its series colors with labeled counts (a dash when
live status is missing).
Confirmation dialogs use a shorter panel than setup/invitation forms, avoiding
an empty full-height dialog for a short warning. A running node exposes a
**Stop/Restart node** sidebar control whose modal offers **Stop**, **Restart**,
and **Cancel**. Dialog panels render on a separate foreground layer while the
page background keeps its normal brightness. Stop uses authenticated shutdown;
Restart waits for shutdown to complete before requesting a start through the
existing daemon launcher.
A failed shutdown prevents starting a replacement. Both operations run on the
background worker and refresh status on completion; Cancel sends no request.
Startup configuration is unchanged. The sidebar shows “Node running” in green
when the node is running and no operation is in progress.
Overview shows its readiness summary and running-jobs chart, with contextual
guidance for unavailable status, a missing farm or a stopped/disconnected node.
Below the chart, node-lifetime counters show local jobs, successful remote jobs,
jobs served to peers, remote failures per thousand remote attempts, and local or
farm cache hits with their percentage of hits and misses; they reset when the node
restarts and are unavailable while its status is disconnected.
Above the chart, “View machines” and “Invite machines” share an action row;
the invitation appears while no peers are connected.
Machine cards show identity, capacity
and connection health first; connection method, toolchains and targets expand
on demand without worker requests. Settings > Cache separates storage, reuse and clearing;
local usage is measured automatically while the page is open and can be opened
in the file manager; unavailable live hit counts show a dash rather than a
fabricated zero. The main navigation and tray expose only Overview, Machines,
Activity and Settings. Settings has a wrapping subtab navigation beneath its heading:
Appearance (theme, main color and window behavior), Builds (capacity and scheduling),
Machine setup (checks, maintenance and Cargo dispatcher), Cache (policy, storage,
reuse and clearing), and Startup (sign-in controls). Appearance is the initial
subtab; the selected subtab and unapplied edits survive navigation within the session.
The Settings heading and subtab navigation stay fixed above the scrolling section
content, so switching between sections of different heights does not move them.
Subtabs follow the heading directly, without a description line, to keep the header compact.
Status refreshes preserve the section content's scroll position. Subtab navigation
stays available while work is busy and is blocked by modal dialogs.
Overview's setup shortcut opens Settings > Machine setup directly.
Check machine and Run maintenance ignore the repository selection. Run maintenance gathers checks,
starts a stopped farm node when an identity exists, clears a temporary unresponsive
marker only when the node answers, and gathers fresh checks after repairs.
Repositories offers Set up & repair for a selected folder or saved row: that explicit opt-in
also installs a missing Cargo dispatcher and enables the selected Git repository
and all its worktrees. The page explains these changes before the action, including
Windows user PATH changes and required terminal/app restarts. Invalid repository
input is rejected before any mutation. If the CLI on PATH is a different install
from the UI's sibling CLI, maintenance stops before dispatcher installation,
repository registration/inventory updates or runtime repairs. It retains the
read-only findings (including both executable paths) and
reports that no changes were made; the user must choose an install, align PATH,
and restart the app before retrying. A missing CLI on PATH remains a warning,
not an install conflict. Opening a page and status polling are read-only.
Maintenance never creates or joins a farm, stops an unresponsive node, changes
startup settings, rewrites project configuration, or clears compile caches.
Missing farm membership links to the existing create/join dialog. Startup controls
remain under Settings, including repair of a stale startup entry.
Machine setup shows progress and outcomes beside the initiating controls. Its
Diagnostics card shows findings after a machine check or maintenance run.
Repository checks and repairs show progress, outcomes and findings inline under
the folder controls or the clicked row. Show details expands healthy checks and
repair hints. Changing folders clears only repository results.
The Repository section keeps the selected path,
registration status and confirmed enable/disable action together. Only enabled
repositories show Disable repository; unregistered repositories show Enable
repository. Unknown or invalid repository status does not offer a mutation.
Enabled registration remains visible in green after confirmation and navigation,
independently of the expiring global notice; dispatcher/PATH/bypass warnings remain
separate so registration never falsely implies that routing is active.
Changing the selected folder clears the old repository status. Dispatcher installation
and removal live in the Cargo dispatcher card in Machine setup. Both buttons remain available without expanding controls and retain
their existing confirmations. The section explains that dispatcher installation
is machine-wide, while repository registration is separate, and removing the
dispatcher leaves repository registrations saved. There is no Advanced controls
section.
Check only performs the same selected-project diagnosis without repairs. Failed maintenance clears stale readiness and
reports a classified retry message; individual repair failures remain in the fresh
report without exposing backend error text. Backend maintenance belongs to
`crabfarm-management::doctor`, with injectable orchestration tests.
Repository and invitation address inputs keep visible labels and show concrete
path/host examples as placeholders. The invitation dialog offers selectable
local addresses using the running node's published listen socket (only while its
lock is held), falling back to the configured socket. Wildcard binds expand to
usable non-loopback interface addresses of the same IP family, deduplicated and
sorted; explicit bindings keep only their own usable address. Opening the dialog
selects the first current suggestion; status refreshes preserve typed input.
Manual host:port entry supports hostnames, IPv6 and forwarded addresses. Guidance
explains that this is the inviter's address, how to choose LAN versus VPN,
which TCP port to allow, and how to use the single-use code on the other machine.
Detection does not claim that an address is reachable from the joining machine.
When farm switching is blocked by a running node or unknown status, the dialog
explains how to cancel and reach Stop/Restart node in the sidebar; a known stopped
node does not show that blocking guidance.
Read-only page, dialog and status text supports pointer selection and the
platform copy shortcut through read-only iced text editors. All edit actions are
rejected, while pointer selection and keyboard navigation remain enabled. Buttons
remain controls, not selectable labels. Generated invitation codes retain their
explicit Copy code action and do not participate in general text selection.
Enabled buttons participate in Tab/Shift+Tab traversal, display a themed focus
outline and activate with Enter or Space (not key-repeat or command shortcuts).
Each sidebar tab label and its selectable page title share a matching outlined
icon, rendered at the appropriate navigation/header size.
The desktop palette uses a selectable main color for the rail crab, primary actions,
selected navigation/choices, input highlights and keyboard focus, with quiet neutral
secondary actions. Settings > Appearance offers Orange (default), Blue, Teal and
Violet, independently of System/Light/Dark. Each color has light/dark tokens that
retain 4.5:1 enabled-control contrast, including hover and press. System mode
follows OS theme changes. UI preferences apply immediately and are saved by the
background worker to `ui-appearance.conf` in the current data home, separately
from node configuration. This includes the automatic desktop-update install
choice, which is off by default. Missing or unknown appearance values use System
and Orange.
Saves wait for ongoing work, run without marking the UI busy, retain the latest
choice and report failures while keeping the current appearance. Status and cache
refreshes wait for an in-flight save; explicit node actions can queue behind it
and remain busy until their own reply arrives. Sidebar node controls retain their
enabled appearance through preference changes and saves, including minimize-to-tray
toggles; rebuilding the view does not briefly dim them. Worktree instances using
the same data home share the saved preference; an open instance keeps its own current
selection. Light-mode content text is ink; dark-mode content text is near white. Primary fills pair with white labels in light mode
and dark ink labels in dark mode. Blue local, teal delegated and amber serving
chart marks use the same theme-aware tokens as their legend. Inter 4.1 regular,
medium and semibold fonts are embedded under the SIL Open Font License without
system installation or runtime download. Page titles are 28 px, section headings
18 px, body text 14 px, control labels 13 px and captions 12 px.
The UI writes best-effort per-process lifecycle diagnostics to
`logs/ui-<pid>.log` in the node data directory, bounded to 256 KiB per file.
Panic records are fixed markers. Update diagnostics record check and install
outcomes, manual/automatic install mode, and update-driven restart and relaunch
events. These records exclude paths, panic payloads, input/environment values
and backend error text. Iced errors are
classified as executor/window/graphics failures without logging their payloads.
The Windows worktree helper uses an identity-checked, read-only, 24-hour exit
observer to persist the actual exit code in its isolated build directory and
show it in Status. It never restarts/kills a node or UI. Native aborts/OOM cannot
be guaranteed to produce an in-process log; missing clean exit is not itself a
diagnosis, and forced helper Stop is not a crash.
The UI filters its 100 ms transport timer before it emits application messages:
only pending worker/tray notifications or due status/cache/invitation deadlines
wake iced. This avoids unchanged-tick widget rebuilds/redraws while preserving
three-second status polling regardless of focus, inactive status-message/invitation
expiry and prompt tray actions/worker replies. Window/key subscriptions forward only handled lifecycle
events and Tab/Escape shortcuts. Activity pages contain up to 500 data rows to
bound selectable-editor layout/event work; paging still reaches all retained jobs.
Disabled buttons are excluded from traversal. While a dialog is open, the entire
background subtree, including selectable metadata, is excluded from keyboard
focus and keyboard input; only the dialog's controls and text participate.

Overview contains readiness, available remote capacity and one attention
indicator, plus a rolling three-minute running-jobs chart. The node keeps up to
60 three-second buckets in memory, recording each category's peak concurrent
local compiles, delegated jobs, and serving slots as counts change. A serving
slot includes reservation and preparation as well as execution. The node returns
these buckets in extensible local status counters, without a wire-format change;
its restart discards them. Status is refreshed even while the window is unfocused
or hidden, and the UI displays each category side by side because their peaks can
occur at different times. Missing status clears the chart; missing or malformed
buckets remain gaps. A node without bucket support uses explicitly labelled
instantaneous samples, which can miss short jobs. Hovering a nonempty bar shows
that interval's Local, Delegated and Serving peaks (or legacy samples), omitting
zero-count series. Zero-count baselines, missing samples and gaps show no tooltip.
Counts cover this node's work, not farm-wide utilization. Below the chart,
Overview groups counters since node start within a single session card: local
routing decisions, accepted remote successes and jobs served for peers; remote fallbacks and nonzero remote
compiler exits; and cache hits and misses. Local decisions include retries and
do not cover wrappers that bypass the node; served jobs include unsuccessful
executions. Cache counts cover eligible lookups, and the groups may overlap, so
they are not a total of unique jobs. A View activity button at the bottom of
the card opens Activity even when live counters are unavailable. Activity history covers retained jobs from
the last seven days and can therefore differ from these session counters.
Machines, Activity and the Settings subtabs carry detail.
Capacity excludes offline/non-accepting peers, known failing job connections,
and host combinations not supported by the current Windows-first release.
Compatibility is conservative and capacity is not a guarantee that a particular
crate's toolchain and target can run on a peer. Activity is node-wide since
restart for Overview counters, not a per-build timeline. Grouped horizontal bars
compare average seconds per successful job for Local (this node's own compiles),
Remote (its jobs delegated to peers) and Serving (jobs compiled here for peers).
Every bar uses one shared linear time scale; labels show seconds and job counts,
and hover details include the average measured source size. Empty bands remain
visible. Bands split at 64 KiB, 1 MiB, 16 MiB and 256 MiB, ending with **256 MiB+**.
The last band combines the existing 256 MiB, 1 GiB, 4 GiB and 16 GiB counters by
summing samples, time and bytes before averaging. Older nodes' combined 1 MiB+
counters appear separately when present; they are never mixed into newer bands.
For submitted jobs, size estimates sum regular `.rs` file sizes under Cargo's
package directory, excluding hidden entries, the root `target` directory and
symlinks. This reads file metadata only; no source content, generated inputs
outside the package or compiled dependencies are counted. Measurements stop at
10,000 visited entries and use an available preparation permit, after releasing
the local slot or confirming the wrapper accepted the remote result. A serving
peer instead sums `.rs` sizes in the validated input manifest under the forwarded
`CARGO_MANIFEST_DIR` (or the rustc source argument's parent when absent), with the
same hidden-entry and root-target exclusions. It never walks submitter paths on
its own filesystem. These estimates cover transmitted package inputs; sources
not sent to the executor cannot contribute. Unavailable sizes count separately
for all three destinations, including admission-only local jobs without a package
directory. Local timing runs from `RunLocal` to `LocalDone`; Remote and Serving
timing each span their observed `Started` to `Exit`, including returned outputs
but excluding preparation, reservation and input upload. Serving timing ends when
`Exit` is sent, before cache bookkeeping and sandbox cleanup. A serving sample is
recorded only after successful execution and delivery, with no observed peer loss.
It does not assert that the submitting wrapper accepted the result. Size collection
itself is outside the timed interval. Failed, disconnected, unstarted and
cache-replayed runs are excluded. Equal source size can still entail different
compiler work. Counters reset on node restart and are independent of job history
and its filters; prior served jobs cannot be reconstructed into timing samples.
The bands do not change remote job eligibility or input size limits. No wire
message layout changes are required.
The primary Activity view lists
submitted and served jobs, newest first, with repository name, crate name, local/remote machine (or cache reuse), status,
relative start time, elapsed time and local fallback reason. The repository
name is a short display basename only (protocol 16 `JobActivity.repo_name`,
sanitized to one path component of at most 64 characters, never a full
path). `crabfarm cargo` sets the initiating repository label for its Cargo
process, even when the output directory is shared or external. In standalone
wrapper mode, the wrapper looks for a Cargo manifest above the compiler output
directory to identify the workspace that started the build, even for
dependencies. For linked Git worktrees it uses the primary checkout's name,
not the worktree directory. When the output directory does not identify a
workspace, it falls back to the compiler's checkout or package directory,
but does not use the names of crates in Cargo's registry or Git cache. Set
`CRABFARM_REPO_NAME` in the build environment to label builds whose shared or
external output directories do not identify the initiating repository.
Protocol 18 carries the sanitized label in `JobRequest` as display metadata
only; it does not affect compiler arguments or cache keys. Older peers can
still execute jobs, but do not send or receive this label. Jobs with no label
show `-`, and previously recorded activity is not relabeled.
Both local and farm cache replays show destination `Cache` while running and after
wrapper acceptance marks them succeeded. A rejected replay followed by a local
retry shows `Local` and its retry reason; an unusable replay returns to queued
with no destination while scheduling continues. On history load, older succeeded
records with no destination or local reason are repaired to `Cache`, since local
and remote execution already recorded their destinations before completion.
The `Start time` column shows compact ages such as `30s ago`, `1m23s ago`,
`1h23m ago` or `1d1h ago`, refreshed with the activity metadata. Ages use whole
seconds below a minute, minutes and seconds below an hour, hours and minutes
below a day, and days and hours thereafter; zero lower units are omitted.
Future start times caused by clock skew show `0s ago`. Only hovering a job's
start-time cell reveals its exact local timestamp with the UTC offset. The tooltip
uses the UI machine's timezone at each job's start, including daylight-saving
changes; if timezone lookup fails, it shows a time explicitly labeled UTC.
Accepted inbound jobs show
`Serving` and the requesting machine, with a separate destination filter. They
are recorded after spec validation: queued while receiving inputs, running when
rustc starts, then succeeded, failed, or disconnected on cancellation, peer loss
or shutdown. Each serving attempt gets a node-local history id, so retries and
peer-chosen job ids cannot overwrite another record. Bare reservations and
invalid requests have no history entry; cache transfers remain aggregate counters.
Metadata is persisted
in owner-only `activity.json` in the node data directory, retaining the last seven
days capped at 10,000 jobs. A dedicated writer coalesces updates and atomically
replaces the file off the job-handling thread. Unfinished jobs are marked
disconnected on restart. Retention is applied on load, updates and reads;
the UI presents compact, column-aligned rows that share the card width without
a horizontal table scroller. The local reason column gets the most space and a
smaller text size so the longest reason fits at the default window size. Crate
names wrap within their column, including names without spaces, and rows grow
to show the wrapped name. Other cells retain their fixed height and top alignment
and truncate in narrow windows. Cells support text selection and copying, but
wheel and trackpad scroll gestures scroll the page, not individual cells.
Headers are distinguished from data, and failed/disconnected states use the
danger color as well as explicit text.
New jobs receive a static calm blue highlight, independent of the chosen
accent so that appearing rows do not read as failures or successes; jobs
becoming succeeded receive a static green highlight, with success-colored
status text retained afterward.
Highlights last at least two seconds and clear on the next normal page refresh;
there is no fade, text-opacity change or animation timer. Highlights follow job
identity and do not replay on unchanged snapshots or filter/page changes. Initial
retained history is static. Updates observed while Activity is unfocused, hidden
or obscured by a dialog do not create highlights or replay when it is reopened.
Normal page refreshes preserve selection in unchanged job metadata by identity.
Crate-or-repo-name search, destination and status dropdowns, and Clear filters share
one horizontal row, which scrolls in narrow windows. Case-insensitive search
matches the crate name or the repository name, and destination/status filters apply
to all retained history before pagination. Separate from the filters, the Per page selector
appears to the right of the pagination summary and offers 20, 50,
100, 200 or 500 rows, defaulting to 20; changing it or a filter returns to the
newest matching page. Compact left/right chevron buttons page
through history, with Previous page/Next page tooltips and disabled controls at
the first and last pages. Filters are presentation-only and do not affect retention
or node-wide summary counters. Search remains editable during
background operations, but an open dialog blocks background search and controls.
Tray page shortcuts change the underlying page without dismissing an open dialog
or clearing its inputs. Write failures emit a
metadata-free warning and are retried; an unreadable/corrupt history prevents
startup rather than silently overwriting it. Pending writes are flushed when
the history is dropped; an abrupt termination may lose the latest updates.
Arguments, paths, environment and
job contents are never retained in history. Jobs bypassing the node are not shown.
`QueryActivity`/`RecentActivity` are appended authenticated-local-IPC-only messages;
existing message tags and destination encodings remain unchanged. Protocol 9
appends `JobDestination::Serving(requester)`; matching protocols are required for
peer jobs, submissions and controls. Older nodes
show history unavailable rather than fabricated jobs. Missing IPC status removes stale readiness
and capacity. Status is refreshed serially every three seconds, including while
unfocused or hidden; Doctor checks run on demand, not in the polling loop. Only
the focused Activity page without a dialog requests job history. It reuses the
last history allocation when the node identity, instance and optional
`activity.revision` status counter match, and computes live elapsed times from
start timestamps. Older nodes lack the counter and use the unchanged full-history
query while Activity is focused. The counter advances on history changes and
pruning; the writer skips cloning and serializing already persisted revisions.
No IPC message or protocol version changes. Settings > Cache scans local
cache usage silently on a fixed fifteen-second cadence while it is focused and
visible (and immediately on first show), outside the status polling loop and
without disabling controls; a queued status poll takes precedence. The page also
offers an explicit "Open cache folder" action that launches the platform file
manager on the cache directory and shows its absolute path as selectable text.
"Change cache folder" opens a folder picker or absolute-path input, defaults to
migrating existing results, and offers starting with an empty cache. A separate
review shows the destination and selected mode. The local node must be stopped;
the operation holds its exclusive `node.lock` for its whole duration, preventing
startup and concurrent relocation. No stop/start or startup changes are implicit.
Destinations must be empty or new, writable, outside the node data directory
(except its default `ccache` folder), and disjoint from the active cache. Existing
ancestors are canonicalized to detect aliases. Migration rejects links/reparse
points and unexpected files at the cache root. It copies encrypted entries and
blobs into an exclusively created sibling staging directory, verifies each file
with BLAKE3, and preserves modification times for LRU. Only after publishing the
prepared folder does it atomically save its absolute path in the owner-only
`cache-location` file under the node data directory. A missing setting retains
the default `<data>/ccache`; malformed/unreadable settings refuse cache open and
clear instead of mutating the default store. Cache open, usage scans, clear and
folder opening all use the selected location. The original folder is retained
for recovery and can be removed manually after verifying the new cache. A failed
copy leaves the saved location and original untouched and cleans its own staging
directory; if saving fails after publication, the verified destination is also
retained. Unrelated configuration and farm data are not moved. Existing binaries
predating this feature continue to use the default cache directory.
Automatic refreshes are silent: they do not replace the status message or disable
controls. Refresh requests coalesce while a poll is pending; a user operation may
queue behind that poll and remains busy until its own reply arrives. The status
bar retains its message rather than flashing a generic working indicator.
Status notices disappear after eight seconds; errors and rejected-input guidance
remain for fifteen seconds. A replacement message starts its own reading window;
silent refreshes, including failed status polls, do not extend or replace it.
Expiry wakes the UI even while unfocused or hidden, and an empty status strip
collapses. Cache-folder progress remains until the operation replies or the worker
exits, then becomes an expiring result. Node start/restart requests remain pending
until a snapshot confirms both a running node and authenticated live status; the
completion notice gets a fresh eight-second window. Pending startup checks live
status every three seconds even while hidden; an unavailable snapshot keeps the
request pending. This window covers the node's address bind retry. If startup is not confirmed
within 150 seconds, a fifteen-second warning replaces the request. Detailed
maintenance/diagnostic reports remain on their page after the status notice ends.

A single background worker executes typed Rust requests using existing APIs
and authenticated loopback IPC, so blocking operations do not block rendering.
Presentation state receives an injected nonblocking worker transport; it does not
start the worker or execute farm operations itself. Rejected submissions leave
the dialog and its inputs open with an error. If a worker exits during an
operation, busy state and stale readiness are cleared and the companion asks to
be restarted instead of remaining stuck or repeatedly polling a dead worker.
IPC credentials and identity keys are not part of presentation state. Peer
transport and wire messages are unchanged. No new HTTP management server or
remote machine administration is introduced. Presentation-policy tests are Rust.

Explicit controls create/join a farm, start/stop the local node, enable/disable
per-user node startup, and clear the local compile cache after confirmation.
When already in a farm, the Machines page offers Join another farm. Its masked,
required join-code input leads to a separate leave-and-join confirmation; a
running node must be explicitly stopped first. Confirmation explains the
`left-farms` backup, failure leaving the machine outside a farm, and loss of
invitation authority if the machine held the old CA key. Switching runs on the
worker without starting the node or modifying startup. A failed switch clears
stale membership and requests a fresh snapshot; raw errors/codes are not shown.
The invitation button is available in Machines; Overview additionally emphasizes
it when no remote machines are connected (offline known peers do not count).
Opening it explains missing farm setup or CA-holder authority instead of leaving
an unexplained disabled control. Only the farm CA holder can issue invitations;
the user supplies a reachable host:port. Codes may be generated while the node is
stopped, as in the CLI; the dialog reminds the user to start it before joining.
Codes are concealed, never logged and cleared from the view when
closed or after their ten-minute validity; code buffers are zeroized on clear
and drop. User-entered join codes use a secure iced text input that is
cleared and destroyed on submission or dismissal; the framework's internal text
and undo buffers do not guarantee zeroization. Generated invitation codes remain
in zeroizing application state, outside editable input history. Invitation
responses from a dismissed invitation dialog are discarded even if another
invitation dialog has been opened in the meantime. Explicit code
copying places it on the OS clipboard, which the app
does not overwrite later. Setup does not automatically start
the node or install a service. Boolean settings use a checkbox and its label on
one row: Accept remote jobs, Compile cache, Retain job inputs for reuse, Share
registry results across worktrees, Minimize to tray (Windows), and Startup at sign-in.
Capacity and cache checkboxes show unapplied drafts independently of numeric-input
validation and remain disabled during background operations. Each section's Apply
button is enabled and emphasized only when its valid draft differs from the latest
reported settings and no background operation is running. Unchanged, reverted or
invalid drafts leave Apply disabled and muted; numeric formatting alone does not
count as a change. Drafts remain available for retry until a status refresh reports
the requested values. Capacity settings are editable under Settings > Builds and
applied through authenticated IPC. That
subtab exposes `build_mode` as four mutually exclusive, selected-state buttons:
Prefer remote sends eligible jobs to the best available peer; Automatic uses free-slot
scores and upload cost, with ties going local; Prefer local uses a free local slot
first and spills eligible jobs to the best peer when local capacity is full.
Adaptive prefers eligible peers and gates local compiler starts on CPU/RAM headroom.
A management operation edits `build_mode` and synchronizes the legacy
`prefer_remote` switch in the current data home's `config.toml`, preserving comments and other
settings and refusing invalid configuration. Saving runs on the background worker,
does not start or stop a node, and requests a live reload with acknowledgement.
The UI reports applied, saved-for-next-start, or saved-but-not-applied. Selecting
the active mode does not write configuration again.
Cargo-config integration and diagnostic export stay in the CLI. The Cargo routing
page combines setup and supported runtime fixes into the maintenance flow above.
Repository selection uses a native folder picker or typed absolute path. Checks
and repairs run on the bounded background worker. Routing checks use the app's
inherited PATH, not terminal aliases or absolute IDE Cargo paths. On Unix, installing
the dispatcher leaves shell profiles unchanged; details explain how to obtain the
required PATH line. Settings > Cargo routing contains this flow, and Overview surfaces it when a
job connection needs attention.
On Windows, macOS and Linux, closing hides the window when a tray is available.
Minimizing on macOS/Linux retains normal OS behavior. On Windows, minimizing
uses normal OS behavior by default. Settings provides a **Minimize to tray**
checkbox, off by default; when enabled and a tray is available, both the system
Minimize command and direct native minimization hide the window to the tray.
The preference applies immediately and is saved alongside theme/accent in the
current data home's `ui-appearance.conf` by the background worker. Existing
preference files without this setting default to normal minimization.
On Windows/macOS, left-clicking restores and activates the UI. Only right-click
opens its menu, which offers Open Crabfarm UI (the bold default item on Windows),
shortcuts to all pages, a disabled Status: Running or Status: Stopped line above
Refresh status, and Quit app (keep node running) or Quit app (node stopped).
Status and Quit labels follow the latest node status snapshot, including manual
refreshes. Page shortcuts restore the window without
dismissing an open dialog; Refresh status uses the existing worker queue.
Linux uses a StatusNotifierItem service over the session D-Bus, with the same
menu and activation actions; the desktop host controls menu presentation.
Tray registration is asynchronous and bounded to five seconds. It requires a
StatusNotifier host, such as KDE Plasma or GNOME's AppIndicator extension;
no host or extension is installed automatically. Tray availability gates hiding:
without a usable tray, close exits and minimize behaves normally. Losing the
Linux host restores the window and disables hiding until the host returns.
Windows/macOS create and retain their native tray on iced's event thread after
the window opens. All adapters send actions to the foreground timer, including
while hidden. On Linux, hiding closes only the presentation window; restore
creates a new window with the retained dashboard/dialog state, because Wayland
does not support hiding an existing winit window. The tray is retained across
window recreation. Explicit Quit removes the tray and exits; exiting never stops the
independent node.
The Windows executable embeds the same crab artwork as the tray/window icon
and uses the Windows GUI subsystem in both debug and release builds, so opening
it does not create a console window.
Setup, invitation and confirmation dialogs are anchored at the window center.
Dialog height is bounded by the padded window; oversized contents scroll rather
than extending outside the minimum-size window. Submit/confirmation and Cancel
stay outside the scrolling content so they remain reachable at the minimum
window size.
Dialogs use a blocking overlay so background controls cannot execute behind them.
Every dialog preserves the page and sidebar brightness in both themes; the opaque
panel and its border distinguish it from the blocked background. Panels omit
shadows because the software renderer can redraw them outside the damaged area,
progressively darkening background pixels during cursor blinks or hover updates.
The sidebar keeps setup/node controls pinned above the status bar; status
refreshes automatically and on demand from the tray menu.
The bottom-left of the status bar displays the companion's build version from
its Cargo package metadata, independently of the selected page or node status.
It also shows `stable` only for a clean Git checkout whose HEAD has a tag exactly
matching `v<package version>` and whose version has no prerelease suffix. All
other builds show `dev`, including optimized builds, dirty or untagged checkouts,
prereleases and builds without usable Git metadata. This is build-time metadata;
source or Git metadata changes invalidate it on the next build.
Navigation scrolls independently when tabs exceed the available height.
Detail pages retain their content height inside the centered scroll viewport so
all settings and diagnostic findings remain reachable in short windows.
Light/dark/system theme selection and orange/blue/teal/violet/red/green/pink/gold
main colors are available and saved across restarts. Main color choices appear in
compact rows with labeled color swatches. On Windows, System reads the OS app
appearance preference at startup, when selected, and on native theme
notifications or window focus; Light and Dark override it.
Startup and node controls expect the companion beside
`crabfarmd`, as does the CLI's existing service implementation.
The worktree helper's Start and Build actions build both the CLI and daemon beside
the UI, so Cargo setup and maintenance have their required executables.
Settings shows a **Startup at sign-in** checkbox reflecting the reported startup
state. Toggling opens a confirmation dialog before changing the entry; canceling
leaves the checkbox unchanged, and it updates after the worker confirms success.
When enabled on Windows, the sign-in registration starts both `crabfarmd` and
the companion `crabfarm-ui` in the system tray; enabling it also starts both
processes immediately.
The confirmed UI action manages per-user sign-in startup for the selected data home. On Windows, disabling removes the Crabfarm Run entry even if it points
at another install; CLI `service uninstall` and installer cleanup retain their
install-ownership guard. On macOS and Linux, disabling startup also stops the
service manager's managed instance; on Windows it only removes registration.
The worker reads startup status after the operation and
reports success only if it matches the requested value. Settings updates that
value immediately on completion, then refreshes the full snapshot. When startup
status is unavailable, no startup action is offered; Settings distinguishes a data-home
mismatch, a missing companion daemon and a failed status read. On Windows,
startup eligibility compares the selected data home with the persistent per-user
`CRABFARM_HOME` in `HKCU\Environment` (expanding `REG_EXPAND_SZ`), or the default
platform data directory when unset. Matching absolute paths, including existing
junction aliases, may check and configure startup even with an explicit override.
Process-only homes that differ from the sign-in home remain ineligible. Registry
read failures and relative homes conservatively disable startup controls. Other
platforms retain startup controls only without a custom home. The UI guard,
diagnostics and post-setup autostart use this shared management policy. A failed
status refresh clears the displayed snapshot without offering farm setup until
a successful refresh confirms no identity. Other operation failures preserve
the last snapshot and display an error.

### Build-only development watcher (Windows)

`scripts/dev-watch.ps1` watches committed local `main` without fetching or changing
the checkout. It builds immutable Git-archive inputs with the existing machine-local
Crabfarm outer/inner wrappers, an isolated external target directory, two Cargo
jobs and a 60-minute build timeout. It never launches runtime processes and never
changes persistent settings. Complete four-executable snapshots and provenance live
under gitignored `.dev/build-watch/`; an atomic `latest.json` pointer advances only
after successful compilation and hash-verified copies. Failures retain the previous
snapshot and retry with backoff; only one watcher runs per checkout. Release output
is never touched. Archived UI builds report `dev`. See `ui/README.md` for commands.
The four executables live directly in `.dev/build-watch/bin/`, alongside provenance
in `latest.json` and diagnostics in `latest.build.log`. Publication hash-verifies a
temporary directory, swaps the complete `bin` directory, then updates provenance;
ordinary publication failures restore the previous directory. Before each Cargo
build, the watcher stops every process it produced from `bin/`, legacy snapshots,
or its keyed isolated target. If one remains, that build attempt is rejected until
its output is no longer locked.
Legacy `snapshots/<id>/` output is migrated on startup, preserving build time;
legacy generations still used by running executables remain until those processes
exit. Cleanup never terminates them. Failed staging copies are discarded. Source archives
and extracted inputs are removed after each attempt, including failed builds. On
startup, historical watcher-owned files are cleaned up without touching unrelated
files or the isolated Cargo target/cache. An explicit Startup launcher can run
`scripts/dev-watch-supervisor.ps1` under Windows PowerShell 5.1; it starts a hidden
PowerShell 7.4+ worker and restarts unexpected exits after 60 seconds. A separate
checkout mutex keeps supervision single-instance even between worker attempts.
`watch.session.log` records worker PIDs and exits; `watch.out.log` and
`watch.err.log` capture the current worker. `Stop` cancels pending restarts as well
as asking an active worker to exit. Installing the Startup entry is an explicit
machine-local opt-in; neither script modifies autostart or persistent settings.

Build attempts stop this checkout's watcher-produced executables before Cargo
starts. `Stop` also stops those executables, recognised by path under
`.dev/build-watch/bin/`, legacy
`.dev/build-watch/snapshots/`, or its
keyed `crabfarm-dev-watch/<checkout-hash>` target, and asks the watcher to exit
after the current step. It never matches by process name alone and never touches
stable installs, `release/`, the self-host debug output or another checkout's dev
build.

## 1. Goals and non-goals

Goals
- `crabfarm cargo build` on a weak machine uses the CPU of the other machines in the farm, with output identical to a local build (same `.rlib`/`.rmeta` semantics, same diagnostics with local paths, pipelined builds keep working).
- Zero cargo configuration: no change to the user's projects; works with any cargo command (`build`, `check`, `test`, `clippy`, `run`, `doc` is local).
- Safe by default: every byte between machines is encrypted and mutually authenticated; only machines that joined the farm can submit or run jobs.
- Fails safe: any infrastructure problem (peer gone, toolchain missing, network error, unsupported flag) silently runs the job locally. A remote result is only used when it is known to be equivalent.
- Cross-platform from day one: protocol and node code have no OS assumptions; path handling is explicit.

Non-goals (v1)
- No NAT traversal or relay: peers reach each other on the LAN or over a VPN (Tailscale/WireGuard) by IP or name. One direction is enough (CF-34): when a job or cache connection cannot be opened to a peer but a control connection exists (the peer opened it), the node sends `DialBack { token }` (16 random bytes) on the control connection; the peer dials the node's own known addresses (none travel in the message; at most 16 dial-back handshakes and first-message waits at once, with the permit released once the first request frame arrives before the job runs so concurrent running jobs are not capped at 16, CF-40), authenticates with mutual TLS as always and sends `Dialed { token }` first, and the node then uses that connection as if it had opened it (`Reserve` or `CacheFetch` next). The submitter bounds its own outgoing dial-back handshakes to 4 per peer (acquired first) and 6 total (below `MAX_UNAUTHENTICATED = 8`) so bursts queue cleanly without starving other peers or overflowing inbound accept; a local queue wait timeout falls back locally without blaming the peer (CF-40). A token is single use, bound to the peer it was sent to, and dropped when its waiter ends (6 s at most). After no address of a peer answered, dial-backs come first for 5 minutes; direct attempts get at most 4 s while a dial-back can still follow. A peer reached neither way gets no jobs for 60 s — an already-working peer (`Direct` or `DialBack`) requires 2 consecutive job-connection failures before being marked `Failing`; housekeeping re-probes online `Failing` peers (at most one probe per peer at a time) once the 60 s pause expires and a reconnect after being offline resets `Failing` to `Untried` so recovery does not wait for another build (CF-40). Failed job-connection attempts in either direction log their cause at `info` level (refusal floods rate-limited). `crabfarm status` shows per peer how jobs reach it (`direct`, `dial-back`, `FAILING`, from the `reach.<node id>` counters). Dial-back was introduced in protocol 7.
- No distributed linking: final binaries, tests, cdylibs and dylibs link on the submitting machine.
- No Unity, C/C++ (`cc` crate) or build-script distribution: cargo runs build scripts locally as usual.
- No sandbox against malicious farm members: all farm members trust each other fully (proc macros and build-time code run on the executing peer).

## 2. Roles and processes

Two programs from one crate: `crabfarm` (CLI, below) and `crabfarmd` (CF-22), the same node as `crabfarm node` but built with `windows_subsystem = "windows"` on Windows so autostart and the installer can run it without a console window. It logs to `<data>/logs/node.log` and takes the same `node.lock`; a second node exits with code 0 after logging why, so service managers do not restart it in a loop.

### Headless administration

The CLI exposes companion workflows through the same management library, without
depending on the UI or adding a network endpoint:

- `status --json` provides one authenticated snapshot; the existing text watch is
  separate. `activity` filters the node's bounded, metadata-only history by crate
  or repository name, destination, and active state before applying a newest-first
  limit. Unavailable activity is an error, not an empty result.
- `machines list` includes offline peers and their full node IDs. Machine tests,
  Remote Build sample tests, and coordinator admission checks accept a full ID or
  an unambiguous exact peer name from the local node. They use the companion's
  bounded probes; a coordinator check uploads nothing and reserves no slot.
- `settings show` keeps saved and reported active values separate and treats
  missing live values as unknown. Settings mutations use the same serialized
  save/reload/confirm transactions as the companion. Capacity and cache policy
  edits take all values in the group together. Saved changes that cannot be
  confirmed on a running node report a nonzero exit status.
- `route remember`, `route list` and `route test` share the desktop repository
  inventory and bounded offline checks. Repository commands accept `--path`,
  defaulting to the working directory. Listing, remembering and testing do not
  enable routing. An ordinary probe runs trusted project build code; `--demo`
  probes a fixed sample in an isolated worktree. Neither proves remote execution.
- `node --start` and `node --restart` request a detached daemon start, without
  changing sign-in startup, and distinguish the request from readiness. Cache
  relocation requires an explicit empty or migrate mode, takes the exclusive home
  lock, and retains the source. `doctor --maintain --path` is an explicit setup
  operation that may install the dispatcher and enable routing for that project;
  `doctor --path` alone only reports findings. `farm addresses` lists candidate
  invite addresses without issuing a join code.

The per-user Windows installer renames in-use executables aside before replacing
them. Once the original path is free, failure to schedule deletion of the renamed
leftover at reboot does not fail the update; the next install or uninstall retries
cleanup without terminating the process that still uses that executable.

CLI and desktop updates fetch releases only from `tanynguyen97/crabfarm` on GitHub; upstream release assets are refused.

Desktop updates reuse the management release client. All channels, including
experimental and development builds, can manually check for newer supported
stable releases. Complete stable desktop bundles using the sign-in data home can install updates
in their current executable folder, including portable archives and Cargo locations; Windows setup currently supports
x86-64 only. Release selection requires a desktop capability marker, checksums
and the host installer/archive. The UI checks at startup and every six hours
on an independent worker. Software updates always shows a Check for updates
button, disabled while an update operation is active or a UI restart is pending.
A View releases and changelog button opens the project's GitHub releases page in
the default browser, including when no update is available or installation is unsupported.
Manual checks do not require installer ownership or the sign-in data home and
never modify the installation. Automatic checks remain limited to supported
installations. Last checked shows the relative time since the latest automatic or
manual check, including failed
checks; before the first completion it shows Never. This timestamp is session-only.
Supported installations show download/verification progress and explicit
installation or persistent opt-in installation when the node is stopped or has
been idle for five minutes. The node tracks admitted local compiler sessions,
remote reservations and machine tests, including queued and preparing work, and
reports its continuous idle time. After staging, the automatic updater requests
an authenticated idle shutdown; the node checks the five-minute interval and
closes work admission atomically with shutdown. If work arrived during staging,
the update is deferred and retried. Older nodes without this capability require a
manual stop. The updater can also stop a running node for a confirmed desktop
update: shutdown cancels jobs, so that confirmation is explicit. A
per-installation file lock serializes CLI and UI updates. The desktop verifies
downloads, stages the installer payload in a private update directory (NSIS
`/STAGEDESKTOP` or `install.sh` into a staging bin directory), validates the CLI
version, acquires the data home's node lock, backs up all managed files and
replaces them. Every desktop bundle must contain the CLI, daemon, Cargo subcommand
and UI. Portable and Cargo locations replace only these four binaries, preserving
unrelated files and any separately registered installation. Registered Windows
setup folders also replace their installer files and update their registered version. A failed replacement attempts rollback and retains recovery
copies; it is not a crash-atomic filesystem transaction. PATH, sign-in startup
and farm configuration are unchanged. The UI automatically restarts to load the new
code after installation. The node is started after a successful update, even if it was stopped beforehand; no
new service or protocol change is required. Prereleases and dev/worktree UI builds remain ineligible for desktop installation.
The CLI update command uses the same current-folder target. SHA256 checksums are obtained from the same HTTPS release,
not a separate cryptographic signature trust root.

Authenticated shutdown is reachable during startup: the node publishes a
shutdown-only authenticated IPC endpoint under separate startup discovery
files before the listener bind retry and the toolchain scan, and a shutdown
request cancels startup (abandoning the scan) instead of waiting for it.
Once the full listener is published,
shutdown tolerates startup ownership before IPC publication: it
retries connection failures within the same 20-second shutdown deadline, then
waits for the lock to be released within the remaining budget. A startup that
exits without publishing IPC counts as stopped; an unreachable owner still fails
at the deadline, without killing any process or bypassing authentication.

At startup, when the configured listen address is not yet assigned to a network interface (for example, Tailscale is still starting at Windows sign-in), the node logs one warning and retries that same address once per second for up to 120 seconds. A shutdown cancellation interrupts this wait. Other bind errors, including an occupied port or denied permission, fail immediately; an address that remains unavailable fails with the original socket error after the deadline. Only a received Ctrl-C signal requests shutdown; failure to register the console signal listener is logged and leaves the background node running with authenticated IPC shutdown available. Windows autostart is a per-user sign-in entry, not a boot service or a process supervisor: it does not restart a node after a later exit.

The commands:

| Command | Purpose |
|---|---|
| `crabfarm ui` | Open the sibling desktop companion detached; repeated launches restore the existing window for the same executable and data home. `crabfarm ui --quit` asks a running companion to exit, waits up to 15 s for it to release its instance and fails when it stays stuck; setup and the uninstaller run it before replacing or removing files. |
| `crabfarm node` | The daemon. Serves jobs to peers (TCP, mTLS) and to local wrappers (loopback IPC). Foreground; background use is `crabfarmd` and `service install`. |
| `crabfarm node --stop` | Ask the running node over authenticated IPC (`Message::Shutdown`, appended in CF-22, no `PROTO_VERSION` change: peers never act on it) to shut down cleanly, then wait until it has released `node.lock` (20 s; exit code 1 when it did not, which is how the installer notices). No process is killed by name. "Is a node running" is a side-effect-free probe (CF-27): `node.lock` is opened read-only only when it exists and a shared lock is tried; a missing directory or file means no node, and nothing is ever created. |
| `crabfarm service install\|uninstall\|status` | Explicit opt-in autostart of `crabfarmd`, per user, no admin rights. Windows: HKCU `Software\Microsoft\Windows\CurrentVersion\Run` value `crabfarm` = the quoted path of `crabfarmd.exe` (and the node is started now when it is not running). macOS: `~/Library/LaunchAgents/dev.tanynguyen97.crabfarm.plist` (`RunAtLoad`, `KeepAlive` only after a crash), `launchctl bootstrap gui/<uid>`. Linux: `~/.config/systemd/user/crabfarm.service` (`Restart=on-failure`), `systemctl --user enable --now`. Every child process has a 20 s timeout. After `farm create`/`join` the Windows node that autostart launched before the farm existed is started again (only when the Run key points at this install). |
| `crabfarm path add\|remove` | Windows: adds or removes the install folder in the user `Path` (HKCU `Environment`), keeping REG_EXPAND_SZ, idempotent, removing only that exact entry, then broadcasting `WM_SETTINGCHANGE` (3 s timeout per top-level window; hung windows are skipped, so the total can be longer). An entry already present once `%VAR%` references are expanded counts as present (it is compared expanded, written unexpanded) and stays where it is, unless an earlier entry in the same PATH holds a `crabfarm.exe` executable: then it moves to the front so a newer install wins over an older one. A folder not yet present is appended, and likewise put at the front when an earlier entry holds a `crabfarm`; `path add` reports that reorder (machine PATH can still take precedence). A PATH value with an embedded NUL character is refused (an error, never truncated). Elsewhere: prints the `export PATH=...` line; no shell profile is edited. |
| `crabfarm enable [--global] [--jobs N]` / `disable [--global]` | Write (and remove) `[build] rustc-wrapper = "<crabfarm exe>"` and `jobs` in `<root>/.cargo/config.toml`, where `<root>` is the WORKSPACE root (`cargo locate-project --workspace` with a 10 s timeout; without cargo, the topmost `Cargo.toml` with a `[workspace]` above the nearest one; refused outside a project; the chosen directory is printed, CF-27) or `$CARGO_HOME/config.toml`, with `toml_edit` so comments and layout stay. `jobs` defaults to local slots plus the free remote slots of the running node, else twice the local slots (cap 128); a `jobs` the user had is kept unless `--jobs` is given and is restored by `disable` (the line carries a `# crabfarm enable` comment, with `(was N)` when it replaced one). A different `rustc-wrapper` already there becomes `[env] CRABFARM_INNER_WRAPPER` (cargo applies `[env]` to the wrapper process too, verified with cargo 1.99.1; a relative path is stored as `{ value = ..., relative = true }`) and `disable` puts it back exactly. A wrapper that comes from OUTSIDE the file (a parent directory's config, `$CARGO_HOME/config.toml`; found with the same precedence cargo uses) is recorded the same way, with an `# crabfarm enable (inherited)` comment, so that the project-level wrapper does not silently replace it; `disable` then only removes the entry. `RUSTC_WRAPPER` or `CARGO_BUILD_RUSTC_WRAPPER` in the environment override every config file: `enable` warns (naming the variable, never its value) that crabfarm is not used until it is unset. An original `rustc-wrapper = ""` is restored and never used as an inner wrapper. The file is written through a uniquely named temporary file, a symlinked `config.toml` is followed (the target changes, the link stays), and CRLF line endings stay. A user's trailing comment on `jobs` is kept and restored. `disable --global --this-install-only` (used by the uninstaller) acts only when the entry points at this very executable. Wrapper mode then behaves like `crabfarm cargo` except for `-j`: local runs chain the inner wrapper. |
| `cargo-crabfarm` (third binary) | `cargo crabfarm <args>` runs `cargo-crabfarm crabfarm <args>`; the inserted `crabfarm` is dropped and the rest runs exactly as `crabfarm cargo <args>` (the wrapper cargo gets is the `crabfarm` binary next to it). |
| `crabfarm farm create [--name N]` | Create a new farm on this machine (farm CA). |
| `crabfarm farm invite` | Print a one-time join code (valid 10 minutes, single use). |
| `crabfarm farm join <code>` | Join a farm. |
| `crabfarm cargo <args...>` | Run cargo with `RUSTC_WRAPPER=crabfarm` and a farm-sized `-j`. |
| `crabfarm status [--watch] [--interval SECS]` | Peers, slots, running jobs, local/remote counters, compile cache hits. `--watch` (`-w`) refreshes live over a persistent IPC connection with visual slot bars, session counter deltas, and live traffic rates until Ctrl+C (`--interval`/`-n`, default 1 s, range 0.1..=3600 s). |
| `crabfarm doctor [--fix \| --dump [--out PATH] [--log-lines N]]` | Check machine/project setup and report fixes; `--fix` repairs safe local issues; `--dump` writes a read-only, secret-free diagnostic report (findings, effective config, cargo wrapper setup, toolchains/targets per node with compatibility check, counters, disk state, and `node.log` tail). |
| `crabfarm cache stats\|clear` | What the compile cache holds and its hit counters; delete it (section 16). |
| `crabfarm <path-to-rustc> <rustc args...>` | Wrapper mode (cargo calls this). Detected when argv[1] is a path whose file stem is `rustc` (or `clippy-driver`). |

Process flow for one rustc invocation:

```
cargo ──spawn──> crabfarm (wrapper) ──IPC──> local node ──mTLS──> peer node ──spawn──> rustc
   ^                 │  (runs rustc itself on RunLocal)              │
   └── stdout/stderr ┘ <────────── stderr lines, artifacts, outputs ─┘
```

- The wrapper is short-lived and stateless. It classifies the invocation (section 5). If it is not remote-eligible, it executes rustc directly except in Adaptive mode, which requests local admission as described below. Without a responsive local node, it runs directly.
- Otherwise it sends a `Submit` to the local node over IPC. The node either answers `RunLocal { permit }` (the wrapper runs rustc itself, holding a local slot until it disconnects) or runs the job on a peer and streams the result back.

### Repository-scoped Cargo routing

`crabfarm route install|uninstall|enable|disable|status` complements (and does not
replace) `crabfarm enable`. `install` copies the CLI into the data directory's
`cargo-route/cargo[.exe]`; the Cargo filename selects dispatcher mode before CLI
parsing. `cargo-route/install.json` is owner-only and records absolute paths to
the underlying Cargo (normally Rustup's proxy), the Crabfarm CLI and data home.
Rustup binaries are never replaced. Installation is an explicit opt-in: Windows
publishes the complete dispatcher copy by rename (an in-use executable may require
retrying after builds finish), then
prepends the dedicated directory to HKCU user PATH while preserving its type and
other entries; Unix prints a PATH line without editing profiles. Windows system
PATH can still take precedence. Rerun install after updating Crabfarm to refresh
the dispatcher copy. Uninstall removes only its files and exact Windows PATH
entry; registrations remain. Run route uninstall before uninstalling Crabfarm.
The Windows uninstaller asks users to remove Cargo routing and quit the companion
UI before continuing; routing removal remains an explicit step so another
installation's dispatcher is not removed. The completion page explains recovery
if routing or project-local wrapper entries remain.

`enable`/`disable` use a bounded, read-only `git rev-parse --path-format=absolute
--git-common-dir` (ignoring Git environment redirects). The canonical common
directory identifies all current/future linked worktrees, even outside the main
checkout; another clone is independent. Owner-only registrations in
`cargo-route-repos/<hash>.json` are written atomically with unique temporary
names. No project config, Git hook or tracked file changes. A moved repository
needs re-registration. Missing registrations mean no opt-in. Unreadable or
malformed records refuse build dispatch rather than risking a local build.

`crabfarm route remote --peer NAME_OR_ID` or **Apply Remote Build route** in the
repository settings replaces the ordinary registration with `{common, peer}`.
Activation requires an installed dispatcher whose installation metadata declares
Remote Build support; refresh a legacy dispatcher with `route install` first.
Status distinguishes a saved Remote Build registration from a missing or outdated
dispatcher. The registration applies to all worktrees; each still requires
explicit Remote Build workspace approval. The dispatcher reads `.git` and
linked worktree `commondir` pointers
in process, checks the current repository and effective Cargo directory/manifest
targets (including `-C` and manifests relative to that directory), and submits
directly using the installation's data home before resolving real Cargo.
On Windows, refreshing a running legacy dispatcher can rename its executable
aside before publishing the staged copy, without terminating Cargo. For an
already Remote Build-capable dispatcher, replacement must not leave a gap on
PATH; if Windows blocks replacement, wait for running Cargo commands and retry.
`build/b`, `check/c`, `test/t`, `clippy` and `nextest run` accept a closed,
bounded verification grammar: package/workspace/exclusion and target
selection, features, locked mode, custom Cargo profiles, and (for tests)
bounded filters; Clippy preserves trailing lint levels such as `-- -D
warnings`. `--release/-r`, `--bin NAME` and `--message-format=json` remain
available where meaningful. The client and coordinator validate the same
grammar independently. Nextest requires `cargo-nextest.exe` beside the
coordinator and is never silently replaced with `cargo test`. Other build
invocations (including manifest overrides, directory changes, toolchain
selectors and unknown aliases) fail visibly. Version, top-level help, exact
`build|check|test --help` (or `-h`),
listing, metadata, locate-project, tree and clean remain local. External
commands such as `fmt` and external-command help are not passed through because
they can invoke aliases or plugins. An unrelated malformed Git pointer does not
block ordinary Cargo; an unreadable record for an identified repository still
refuses build dispatch.
Stderr reports coordinator, admission and execution waits, start ID and failures.
`route enable` restores wrapper routing (including Prefer remote, which permits
local compilation), `route disable` unregisters, and `CRABFARM_ROUTE=off`
explicitly bypasses both modes. Absolute paths to real Cargo bypass the shim.
The desktop inventory's compile probes are wrapper-only and are disabled for
Remote Build registrations; run ordinary `cargo check` in an approved workspace
to verify the selected coordinator.

The desktop separates **Build placement (rustc wrapper)** (Automatic, Prefer
remote, Prefer local, Adaptive) from **Repository Cargo dispatch**. The saved
repository inventory distinguishes Not routed, Wrapper routing and Remote Build,
and displays the saved coordinator, including for an unavailable worktree path.
The selected directory's approval is reported separately from the Git-common
registration. It reflects matching local `[[remote_workspaces]]` policy, not a
validation of the listed files. Switching worktrees invalidates a previous check.
The peer picker shows known farm peers, their observed online/offline state,
and their full node IDs. Online presence alone does not indicate hosting. **Check
coordinator** reuses the authenticated admission handshake for Cargo profile 3
(ephemeral, also the default before approval), 4 (retained), or 5 (retained with
workers), verifying the
required toolchain and checking the workspace's installation pin when present.
The desktop displays the reason returned by a coordinator that refuses admission.
The background check disconnects before sending any workspace data; it does not
submit a build, change configuration or reserve future capacity. Applying in the
desktop requires a successful check for the chosen peer, directory and profile;
it does not approve any worktree. Dispatch still verifies approval and admission
on every invocation. No scheduling mode or protocol message is added.

For ordinary wrapper registrations the dispatcher routes build/b, check/c, test/t and clippy through the
existing Crabfarm Cargo launcher only for an enabled target repository and when
`CRABFARM_ROUTE` is not `off`. Global options and +toolchain selectors remain
intact. `--manifest-path` selects the target repository; ambiguous/repeated
manifest options, missing/non-file manifests, unsupported `-C` directory changes or non-UTF-8 arguments pass
through conservatively. Other Cargo commands and user-defined aliases pass
through. Non-UTF-8 arguments are preserved unchanged, never lossy-converted by
the dispatcher. Test execution and linking remain local under existing rules.

The launcher accepts the underlying Cargo explicitly through a child-only
`CRABFARM_REAL_CARGO`, removes it before starting Cargo, and otherwise resolves
real Cargo while excluding dispatchers. This avoids PATH recursion for both
entry points and keeps Rustup toolchain selection. Existing inner wrappers and
user job-count precedence remain; dynamic farm-sized jobs are used only when no
count was selected. Stdio and exit status propagate. CLI children are owned
process trees with a 24-hour deadline; Ctrl+C ends only that tree (exit 130).
Infrastructure fallback diagnostics never dump arguments or environment values.
If Crabfarm is missing, ordinary Cargo is used with a visible routing-fallback
message; existing Cargo config still applies. Missing/invalid underlying Cargo
fails with a repair hint rather than recursing.

`route status`, Doctor and the UI check installation, executable PATH resolution,
repo registration and bypass state without changes. They cannot verify shell
aliases/functions or absolute IDE/agent Cargo paths. Readiness is not a promise
that jobs will run remotely; node availability and per-job safety still decide.
No peer messages, transport rules or protocol version change.

The companion's Overview, Activity and Cargo routing settings show a non-blocking
warning when the selected repository has a known Git common directory but is not
registered. Selecting a repository queries management off the render thread;
normal status refreshes recheck coverage, and replies for a previous selection
are discarded. **Enable repository routing** calls the same management operation
as `route enable`, using the discovered canonical Git common directory. It covers
all existing and future worktrees without changing project files, installing the
dispatcher or editing PATH. The action is disabled with progress while pending;
its management reply re-reads status, clearing the warning on registration. A
failed enable keeps the warning and provides a fixed, path-free retry message.
Missing Git identity or unavailable status never claims missing registration or
offers an enable action. A routing bypass is explained separately and remains in
effect after registration; dispatcher installation/PATH issues still require setup.
This is coverage of the explicitly selected repository, not inferred job coverage:
authenticated activity remains metadata-only, without repository paths (the
protocol-16 repository display name is a single sanitized basename, never a
path). Absolute
Cargo executables, shell aliases, ambiguous Cargo targets and other dispatcher
bypasses retain the limitations above.

## 3. Farm identity and security

- **Farm CA**: `farm create` generates an Ed25519 CA key and self-signed CA certificate (rcgen). CA key file stays on the creating node (`ca.key`, file permissions owner-only). The farm id is the SHA-256 of the CA certificate DER; its first 16 bytes in lowercase hex are the *short farm id*.
- **Node identity**: each node has an Ed25519 key and a certificate signed by the CA. Subject CN = node name (default: hostname); SAN contains the node id (random 128-bit, hex). Validity 10 years in P1. Revocation (P2): CA-signed revocation list gossiped between peers.
- **Join code** format: `cf1-<token>-<fp>@<host>:<port>`, where `<token>` is 16 random bytes and `<fp>` is the first 16 bytes of the inviter node's **certificate** SHA-256, both in unpadded lowercase base32 (RFC 4648 alphabet, `data-encoding` `BASE32_NOPAD` lowercased). The joiner connects with TLS, pins the inviter's cert by `<fp>` (it has no CA yet), sends `JoinRequest { token, node_name, public_key }` (the raw Ed25519 public key; there is no CSR); the inviter checks the token (single use, 10-minute expiry, constant-time compare), **generates the node id itself** (random 128-bit, never equal to an existing member's; the joiner cannot choose it), signs a node certificate with that id, and returns `JoinAccepted { node_id, node_cert, ca_cert, known_peers, cache_key }`. The joiner checks that the certificate carries the returned id and its own key. `PROTO_VERSION` is 16 (16 adds the metadata-only repository display name to `JobActivity` and the local IPC admission messages, with a legacy activity layout for observer downgrades; 15 adds the experimental MSVC link profile to `JobSpec`; 14 admits metadata-only binary and test invocations under both classifier and executor guards; 13 adds local-only library tracking over IPC; 12 adds wrapper-owned output publication, acknowledgement and installed-only peer diagnostics; 11 adds executor stage timings on job connections; 10 adds explicit stable compiler-path bindings to `JobSpec` and requester bindings to `CacheFetch`; 9 adds served-job activity, 8 adds local admission reasons; 7 added `DialBack`/`Dialed` (CF-34); 6 added `JoinAccepted.cache_key`, `LocalDone.capture` and the cache messages `CacheQuery`, `CacheHave`, `CacheMiss`, `CacheFetch` (CF-28, section 16); 2 added the CA-chosen node id, 3 added `Submit.force_local` (CF-18) and `Message::Keepalive` (CF-19), 4 added `JobSpec.build_env` (CF-21), 5 lets the executor send `Keepalive` on a job connection (CF-25)). Only a node holding the CA key can issue invites in P1. Invites live in `farm/invites.toml` as SHA-256 hashes of the tokens (so the CLI process and the node process share them without the file holding a redeemable token). Every connection's `Hello` must carry the node id of the certificate it arrived under; only a `JoinRequest` first frame is accepted without a client certificate.
- **Transport**: TCP + rustls, **TLS 1.3 only**, ring provider, mutual authentication. Both sides require a peer certificate chaining to the farm CA (custom verifier: single-level chain, CA pinned by DER equality, validity checked, ignores hostnames). There is no plaintext or anonymous mode.
- **Local IPC**: TCP on `127.0.0.1:<ipc_port>` with a 32-byte random token from `ipc.token` in the node data directory (owner-only permissions, regenerated at each node start). The first frame on an IPC connection must carry the token and the protocol version of the caller (`IpcAuth { token, proto }`); otherwise the node closes the connection. A caller with the right token and another protocol version (an older wrapper binary, say, whose frame has no version) gets one `Error` frame that says to install the same version everywhere, and the connection is closed: the wrapper then builds the crate itself, at once, and never misreads the node's later frames. The token is checked first, so a process without it learns nothing, not even the version. The restricted read-only observer can reconnect to the audited protocols 7 through 15 as described under Adaptive local admission; the node still authenticates every connection and rejects mismatched submissions and controls. The node logs the refusal once per start; the wrapper prints it only with `CRABFARM_LOG` set.
- **At rest on the executing peer**: blobs a peer keeps for later jobs are encrypted with the *submitting* node's blob key (`blob.key`, 32 random bytes, never written on other peers; sent inside the TLS session with each job). XChaCha20-Poly1305, random 24-byte nonce per blob, the blob hash as associated data. Plaintext exists only in the job sandbox while rustc runs; the sandbox is deleted when the job ends (success or failure). Nodes may set `retain_blobs = false` and per-path `sensitive` prefixes (config) so blobs from those submissions are deleted after the job. Recommendation for the owner: BitLocker/FileVault/LUKS on every farm machine, because rustc must read plaintext sources during the job.
- **Resource limits against misbehaving peers**: a node serves at most 256 inbound connections at once and at most 8 that have not yet proved to be farm members (TLS handshake and first frame pending, or a join in progress); more are dropped at accept. A job connection with no frame in either direction for 10 minutes is closed (the executor lifts this while rustc runs; the job timeout bounds that phase, and the executor's 5 s keepalive plus the submitter's 30 s idle limit detect a vanished peer, section 4). At most 128 local IPC connections may wait for their `IpcAuth` at once (2 s each; matching `MAX_JOBS = 128`, CF-44); more are dropped at accept and logged at `warn` (CF-19). The blob upload of one job has an overall deadline of 10 minutes on both sides, in addition to the per-frame wait (executor: `receive_blobs`; submitter: every chunk send), so a slow trickle cannot hold a reserved slot. A `Link` that is dropped aborts its reader task, so a silent peer cannot keep the socket open. `JobSpec.crate_name` must be a valid crate name (letters, digits, `_`, at most 128 characters) equal to the `--crate-name` argument, and is logged only through `log_safe`. Blob reassembly accepts only full `CHUNK_SIZE` chunks before the last one, at most 256 MiB per blob, and at most 64 blobs / 1 GiB in flight per node. `invites.toml` changes run under an exclusive lock on `farm/invites.lock`. Peer names are escaped and cut to 200 characters before logging. Job errors and compiler diagnostics are reported without their payloads in operational logs; `Debug` output also omits tokens, blob keys, and environment values.
- **Trust model**: any farm member can run arbitrary code on any other member via proc macros. Only join machines you own.

Secret files (CF-19): the identity files (`ca.key`, `node.key`, `blob.key`, `cache.key`, `node.id`, certificates), `ipc.token`, `ipc.port`, `listen.addr` and `farm/invites.toml` are written through one function (`secfile::write_private`) to a temporary file and renamed. Unix: mode 0600 from creation. Windows: an explicit protected DACL (`SetNamedSecurityInfoW`, inheritance cut) with exactly one entry, full access for the current user's SID, given to the file AT CREATION (CF-25: `CreateFileW` with `SECURITY_ATTRIBUTES` carrying a protected DACL, `CREATE_NEW`, not `SetNamedSecurityInfoW` afterwards), so there is no moment at which the file is open to others; failure to create it fails the write, so no key file exists with an inherited ACL. A stale temporary file is deleted first and the file is always created fresh (Unix: `create_new` with mode 0600). A test reads the DACL back and checks the single ACE.

Readiness: the node publishes `ipc.port`, `ipc.token` and `listen.addr` only after toolchain scanning and runtime initialization complete, immediately before starting the IPC and peer accept loops. Discovery files must not advertise a node still blocked in compiler discovery.

Data directory (via `directories`, `ProjectDirs::from("dev", "tanynguyen97", "crabfarm")`):
Windows defaults to `%APPDATA%\tanynguyen97\crabfarm\data`, macOS to
`~/Library/Application Support/dev.tanynguyen97.crabfarm`, and Linux to
`~/.local/share/crabfarm` (subject to XDG overrides). The default compiled-result
storage folder is `ccache/` under that directory. Existing upstream data and
startup registrations are not migrated or removed automatically. To reuse an
existing data home, explicitly set `CRABFARM_HOME` to its path; startup remains
an explicit opt-in operation using the fork's launchd label on macOS.

`config.toml`, `node.lock` (exclusive lock held by the running node, CF-19), `farm/ca.crt`, `farm/ca.key` (creator only), `node.key`, `node.crt`, `node.id`, `blob.key`, `cache.key` (the farm's compile-cache secret, section 16), `ccache/` (the default compile cache: `entries/` and `blobs/`), optional `cache-location` (absolute compile-cache location selected locally), `ipc.token`, `ipc.port`, `listen.addr` (bound peer address, written by the node), `peers.toml` (learned peers), `cache/` (blob store), `jobs/` (sandboxes; emptied at node start), `logs/node.log`, `depgraph.bin` and `hashcache.bin` (node caches), `rustc-id/` (wrapper cache of `rustc -vV` per compiler), `env_forward.toml` (variables a crate was seen to read, per crate; blocks remote builds, never forwarded, section 9). `CRABFARM_HOME` replaces the whole directory. One node per directory: `crabfarm node` takes an exclusive lock on `node.lock` first, before logging, the sweep of `jobs/` and the binding of any port; a second node on the same directory exits at once with "another crabfarm node is already running" and has touched nothing (the lock dies with the process). Use another `CRABFARM_HOME` to run a second node on one machine.

## 4. Discovery, membership and load balancing

- **mDNS** (`mdns-sd`): service type `_crabfarm._tcp.local.`, instance name = node id, TXT: `f=<short farm id>`, `v=<protocol version>`. Nodes ignore other farms. mDNS is unauthenticated multicast and the farm id in `f=` is readable by anyone on the LAN, so its input is bounded: a queue of 64 events (dropped when full), candidates deduplicated by (instance, addr) and capped at 64 (a new one replaces the oldest candidate that never handshook as a farm member), at most one connection attempt per candidate per 30 s and 4 new candidate connects per second overall. A candidate counts only when its TLS handshake yields the node id it announced.
- **Static peers**: `config.toml` `peers = ["desktop.tailnet:47070", "10.0.0.5:47070"]` for VPN/remote use.
- **Addresses from the network (CF-19)**: addresses learned from gossip (`PeerList`, also the list in `JoinAccepted`) and from mDNS must be IP literals with a real port and are dropped when unspecified (`0.0.0.0`, `::`), multicast, broadcast, loopback, link-local (169.254.0.0/16, fe80::/10) or one of the cloud metadata addresses (`100.100.100.200`, `192.0.0.192`, `fd00:ec2::254`; an IPv4-mapped IPv6 address counts as its IPv4 address; CF-25); host names are not accepted from the network (static `peers` in the config may use them). Loopback addresses are kept only when a configured static peer is itself on loopback (`127.0.0.1`, `::1`, `localhost`; farms on one machine, the tests), and for the join list when the join code pointed at loopback. mDNS never allows loopback.
- **Gossip**: on each connection, both sides exchange `PeerList` (node id, name, addresses, last seen). Learning one address is enough to find the whole farm. Learned peers persist in `peers.toml`.
- **Status**: each node keeps a TLS control connection to every reachable peer and receives `Status` pushes every second while either side has active work, every 10 s otherwise:
  `Status { node_id, host_triple, slots_total, slots_busy, queue_len, speed, toolchains: [ToolchainId], targets: [triple], accepting }`.
  `speed` is a relative per-slot throughput score (reference core = 100). **P1: the constant 100 for every node; the benchmark is P2.** `Status` is pushed immediately when a node's busy count changes, in addition to the 1 s / 10 s timer.
- **Control connections**: both nodes may dial each other; duplicates are harmless and a dialer drops its new connection when one to that node already exists. A control connection with no frame (status pushes included) for 60 s is closed; dialers reconnect with exponential backoff (1 s up to 60 s). A node advertises itself in `PeerList` with the addresses of its `listen` socket (a wildcard expands to the non-loopback IPv4 addresses of the machine).
- **Job connection**: a separate TLS connection per job. After `Hello` its first message is `Reserve`, which the executor answers with `Reserved` or `Busy`; then `JobRequest` follows. A control connection starts with `PeerList` or `StatusUpdate`.
- **Liveness of a job (CF-25)**: a peer that freezes mid-job (lid closed, Wi-Fi gone) sends no reset, so silence is the only signal. Every peer TCP connection has SO_KEEPALIVE (about 10 s idle and probe interval; `socket2`). From the `JobRequest` to the end of the job the executor sends `Message::Keepalive` every 5 s on the job connection, whatever rustc is doing (protocol 5). The submitter accepts at most 30 s without any frame from the peer, outside the blob upload (which keeps its own 10-minute deadline; each chunk sent counts as progress), and one overall deadline per remote attempt of `job_timeout_min` plus 120 s that a trickle of stderr lines cannot extend. Either limit abandons the peer and the job runs locally. The node's own keepalive to the wrapper (section 11) is sent only while the job is demonstrably alive: not while a peer has been silent for 30 s, so a dead peer shows up at the wrapper's 30 s fallback as well; it stops for good once `RunLocal` was sent.
- **Scheduling** (on the submitting node, per job):
  1. Candidates are peers that are reachable, `accepting`, and can run the job now: toolchain installed (or installable, see section 7: an installing peer is not a candidate for that job), target installed, and (proc-macro jobs or jobs with `--extern` proc macros) `host_triple == submitter host_triple` until P3.
  2. Local slots count as a candidate (the local node itself) with link cost 0.
     `build_mode = "prefer_local"` chooses local whenever a local slot is free,
     regardless of peer scores; when local is full it selects the best eligible
     peer with a free slot. `build_mode = "prefer_remote"` selects the best
      eligible peer whenever one is free. `"adaptive"` also prefers the best free
      eligible peer and resource-gates local fallback. `"automatic"` uses the scoring below.
     The optional `build_mode` overrides legacy `prefer_remote`; when absent,
     `prefer_remote = true` means Prefer remote and false means Automatic.
  3. Score = `free_slots * speed - link_penalty(upload_bytes)`, where `link_penalty` is one reference slot (100 points) per second of upload at the measured peer bandwidth (EWMA over uploads of at least 2 MiB; default 100 Mbit/s until measured). `upload_bytes` counts the inputs not yet sent to that peer (the submitter remembers what it sent; peers keep blobs). `free_slots` of a peer is its reported free slots minus the reservations this node is about to make; a reservation stops counting once the peer confirmed it. Pick the max; ties go local. Peers without a free slot are never chosen. Local has `free local slots * 100` and link cost 0. Config `prefer_remote = true` picks the best peer with a free slot even when local slots are free.
  4. A slot is reserved on the chosen peer with `Reserve` (on the job connection); if the peer refuses (full) or is unreachable, retry the next candidate once, then run locally. The whole open phase (connect, handshake, `Reserve`) of one job has ONE deadline of 12 s over all addresses and both candidates (CF-27): the addresses of a peer are connected at the same time, the first that answers wins and is remembered to go first next time (the others start 300 ms later then), and the wrapper's liveness is touched only when the peer actually answered. Input collection (the expensive step) only happens after a first scoring without upload cost says a peer beats local. With the compile cache on, the inputs are collected first for every eligible job, because the cache key needs their hashes (section 16).

### Learned placement investigation

Placement continues to use the deterministic score in both planning passes.
Candidate views are ordered by node ID and equal peer scores keep that order.
The serving node advertises reference speed. Status capabilities describe cache,
input reuse and farm-host support. Compiler and target advertisements govern
eligibility, and a controlled MSVC link request carries a separate compatibility
profile that the executor verifies. Those values provide compatibility and
operational context for measurements. A learned timing estimate would have no
authority to relax any of those checks.

The offline CF-28 loopback fixture probes the current timing boundary using two
temporary homes, mutual TLS and owner-authenticated IPC. It checks same-instance
counter deltas after a cold build with successful remote results and a sandbox-path
retry, and after a target wipe followed by cache replay. Replay must increment the
cache counters without contributing accepted or unused remote compiler samples
or remote job counts. The fixture also checks replayed outputs and Cargo freshness.
Run the bounded local/remote comparison with the command in the Batch 5 roadmap.

The following gaps block a persisted recommendation.

- **Attribution.** `RemoteTiming` lives on the submission and accumulates the
  open phase for up to two candidates. A successful second reservation can
  inherit a first peer's connect and reserve time in the accepted bucket.
  Stage totals and size bands omit the job, peer, load and paired phase data.
  The local elapsed interval includes the inner wrapper, which can replay a
  cache hit without revealing whether rustc ran. Local completion counts also
  omit wrapper bypasses. Local source size comes from a bounded directory walk,
  while serving size comes from the prepared manifest, so even the size bands
  need a common feature definition. Node-wide build reports and their saved
  summaries cannot recover these distinctions.
- **Prediction.** Collect a bounded record per reservation attempt with locally
  measured open and reserve time, input bytes actually sent and reused, staged
  output bytes, and observed completion time through wrapper acceptance. Keep
  compile, cache replay, rejection, retry, timeout and disconnect outcomes
  separate. Timed-out attempts are censored observations and still matter for
  cost and reliability. Output staging can overlap compilation, so fit against
  elapsed wall time and use stages to explain it. Qualify local samples by
  compiler execution or known wrapper state. A candidate model would use robust
  per-bucket medians and a spread estimate, with buckets for invocation class,
  size, host/target, toolchain and comparable load. Require sufficient recent
  observations on both sides and an improvement margin above the uncertainty.
  The first planning pass also needs features available before preparation.
  Upload estimates use sent-blob history and recent throughput, and preparation
  can already have been paid for by a cache lookup. A recommendation after
  preparation can only reason about the remaining work.
- **Persistence and invalidation.** Any profile should be local to the node home
  and scoped to the farm, authenticated peer, executor/compiler identity and
  target. Include the MSVC compatibility fingerprint for controlled links and
  invalidate affected estimates when the schema, peer enrollment, compiler or
  target, link profile, wrapper behavior or capacity/load regime changes. Link
  estimates need independent expiry for changes in path or reachability. Current
  status lacks an executor generation that reliably identifies same-ID hardware
  or runtime changes. A short TTL limits this window. Cap serialized bytes,
  bucket count, samples per bucket and age, use private atomic replacement off
  the scheduling path, and discard corrupt, expired or unknown-version data.
  Persist numeric features and bounded identity keys only, with no arguments,
  paths, environments, content hashes of job inputs or credentials.
- **Decision safety.** First compare recommendations in shadow mode using
  fixed local and remote controls and held-out physical runs. Passive samples
  are biased by current placement and cannot show the cost of the unchosen
  destination. TLS establishes peer identity but peer-reported compiler time is
  still untrusted as a score input. Use locally observed outcomes and bounded
  effect sizes. Any later opt-in should start in Automatic and consult only
  already eligible candidates with spare capacity. Keep explicit modes, adaptive
  admission, FIFO and waiting jobs, reservation accounting, retry order and
  budgets, and result validation authoritative. Use the existing decision when
  evidence is missing, stale or uncertain. Validate reversibility and starvation
  under contention along with total Cargo wall time, including different machines,
  job classes, cold and warm inputs, and direct and dial-back links. The loopback
  probe establishes outcome accounting on one host. Physical performance and
  fairness evidence are still required.

### Capacity and admission

- **Live capacity and scheduling**: Settings provides editable serving/local slots and remote-job acceptance with Apply. Management validates and atomically saves only those fields, preserving TOML comments and unrelated values, then sends `ReloadSettings` over owner-authenticated local IPC and waits up to 5 seconds for `SettingsReloaded`. UI apply operations hold a cross-process administrative lock across save, reload and active-value confirmation, serializing cooperating clients; the separate short-lived editor lock still protects atomic edits. Manual edits and standalone save/reload calls do not participate and can supersede an operation; confirmation observes active values, not file provenance, and cannot guarantee persistence against such edits. A stopped node reports saved-for-next-start; missing acknowledgement reports saved-but-unconfirmed and permits retry. Mode selection uses the same save/reload path, with canonical TOML spelling and the legacy preference mapping owned by platform configuration. Runtime reload changes `slots`, `local_slots`, `accept_remote_jobs`, build mode (including legacy `prefer_remote`), adaptive CPU/RAM thresholds, proc-macro input policy (`proc_macro_policy`), cache policy (`cache`, `retain_blobs`, `cache_worktrees`, `cache_max_gb`, `cache_entries_max_gb`, `cache_max_age_days`), and the Remote Build hosting opt-in (`remote_build`). Other settings remain startup-only. Invalid configuration retains the active settings. Slot increases wake waiting local admission immediately. Decreases preserve current jobs and block new starts until holders drain below the new limit; serving slots may be 0–128 and local slots 1–128 (the Cargo concurrency limit); zero serving slots disables new serving. Peer status is pushed on reload and UI capacity reflects running-node status rather than assuming disk values are active. Adaptive telemetry runs throughout the node lifetime so entering or leaving Adaptive needs no restart. The Remote Build hosting flag uses an extensible status counter without changing the message encoding or protocol version; a reload acknowledgement alone does not confirm the active value.
- **Backpressure**: a node never queues more remote jobs than `slots_total`; it refuses with `Busy`. `slots` (serving capacity) and `local_slots` (concurrent local rustc runs, default half the logical CPUs, minimum 1) are separate. The UI displays system core and thread counts and explains the default slot calculation in a tooltip. Its own local wrappers get a `RunLocal` permit when a local slot is free, else they wait in a FIFO.
- **`crabfarm cargo -j`**: if the user chose no job count in any way (`-j N`, `-jN`, `-j=N`, `--jobs`, `--config build.jobs=`, the `CARGO_BUILD_JOBS` variable, or `build.jobs` in a `.cargo/config.toml` from the working directory up or in `<CARGO_HOME>/config.toml`; user-set values win and crabfarm adds nothing), `crabfarm cargo` sets `-j` = local slots + sum of free remote slots of reachable peers, capped at 128. Cargo's jobserver then admits enough wrappers; the node's local permit queue keeps local rustc processes within local slots.

- **An existing rustc wrapper (CF-19)**: `crabfarm cargo` looks for the wrapper that cargo would use without it, in cargo's order: the `RUSTC_WRAPPER` variable (set but empty switches a configured wrapper off), `--config build.rustc-wrapper=...` (repeated `--config` options apply in order and the last one that sets the key wins, as in cargo; a `--config <file>` path counts like a setting, CF-25), the `CARGO_BUILD_RUSTC_WRAPPER` variable, then `build.rustc-wrapper` in the `.cargo/config.toml` (or `config`) files from the working directory up to the root (the nearest wins) and in `<CARGO_HOME>/config.toml`; a relative value with a directory part is relative to the folder that holds `.cargo`. (`cargo config get` is nightly-only, so the files are read directly.) It stores the result in `CRABFARM_INNER_WRAPPER` for the cargo it starts, and the wrapper process runs every LOCAL rustc invocation (passthrough, `RunLocal`, `RetryLocal`, fallbacks) as `<inner> <rustc> <args>`, so sccache and the like keep working for what is built on this machine. Remote runs are not affected, and a result that came from a peer is not compiled here at all. crabfarm itself (file stem `crabfarm`, or the running executable) is never used as the inner wrapper.

Management owns typed `update_build_mode`, `update_proc_macro_policy`,
`update_cache`, and `update_capacity` transactions. Each holds the administrative
lock from save through reload and active-value confirmation; the UI only presents
their outcomes. Errors before persistence completes remain operation errors;
after a successful save, the outcome distinguishes applied, saved-for-next-start,
and saved-but-unconfirmed (retaining the reload/confirmation error for callers).
The UI does not expose underlying errors and retains its completion refresh for
all saved outcomes. Standalone setters and apply functions remain available and
do not acquire the encompassing administrative lock themselves.

### Adaptive local admission

`build_mode = "adaptive"` is opt-in and requires a node restart after saving.
Wrappers sharing a data home share its FIFO local compiler admission queue,
including incremental builds, linking and Clippy. Version and `--print` probes
and build-script probes bypass admission to avoid circular waits. Build-script
execution, external C/C++ tools and unrelated processes are not queued.
Other than the library tracking path below, local-only invocations use the
appended authenticated-IPC-only `QueueLocal` message (job ID, crate name and structured local reason only); they never collect
inputs, enter the compile cache, or become eligible for remote execution. Reasons
distinguish `Incremental`, `TestHarness`, `Linking`, `NonRustcDriver`, `NativeCpu`,
`CustomTarget` and other `UnsupportedInvocation` cases. The reason is visible
while queued, retained while running and after completion, and used in the
`RunLocal` response and `local.<Reason>` counters. No arguments, paths, environment
values or raw classifier diagnostics are sent. The classifier's first rejection
is preserved (a binary with incremental enabled may report `Incremental`).
Protocol 8 adds the reason to `QueueLocal` and appends the new `LocalReason`
variants; existing message discriminants and existing reason encodings stay
stable. Wrappers and nodes must use matching protocol versions; a mismatched node
rejects IPC and the wrapper retains direct local fallback. Read-only management
observers may query protocol-7 through -17 nodes from protocol 18: `FarmStatus` and
existing `RecentActivity` records retain their protocol-7 encodings, including all old local
reasons; protocol-18 observers decode the pre-16 activity layout and see no
repository name for those records. After the exact authenticated rejection from one of those versions, the observer
reconnects with the same owner-only token and that older protocol. Its connection is
private and exposes only status/activity queries; submissions, node controls,
other errors and all other version pairs retain strict version checks. Persistent
CLI status observations reuse this connection and rediscover it on node restart. Old activity records remain readable but their lost reasons cannot
be recovered.

**Local incremental libraries.** In every build mode the wrapper can send
`TrackLocalLibrary` over authenticated local IPC for a plain rustc library that
would be eligible except for incremental compilation. It uses the local slot
queue and executes the original compiler arguments and inner wrapper. It never
prepares a remote job or looks up/stores a compiler result. Initially it requires
ordinary named `.rmeta`/`.rlib` outputs with JSON artifact notices, and excludes
proc macros, native inputs, explicit output paths, build-script probes and
`sensitive`/`local_only` producers. It sends only the crate name, expected output
paths and extern paths (at most two outputs and 256 externs, each at most 4096
bytes). No raw arguments, diagnostics, environment or source paths are sent.

A pending entry from this path cannot satisfy a dependency until the wrapper
reports the matching rustc artifact notice. The node verifies that the file is
nonempty, within the per-file transfer cap and has a different stamp from the
pre-compilation file, and records its content hash before acknowledging. The
wrapper then delivers the original notice to Cargo. Sending the notice is bounded
by the two-second IPC write timeout; verification has a separate 30-second
deadline. Keepalives are not acknowledgements and do not extend that deadline.
A missing acknowledgement disables tracking without altering the compiler exit
status. The wrapper explains this with `CRABFARM_LOG` set; the node counts tracked
sessions that disconnect before compiler status as `local_library.tracking_disconnected`.
Once verified, pending metadata can satisfy a pipelined consumer; success
retains the verified record. Failure, disconnect or a changed artifact invalidates
the record. Completion and repeated notices cannot establish a new baseline from
a changed file. The graph persists only completed records in the existing local
format. Other unsupported invocations and node bypasses still leave unrecorded
artifacts. Protocol 13 appends the three local tracking messages and leaves past
frame encodings unchanged. Older nodes refuse the new wrapper's IPC version;
normal local fallback still works.

A single node-owned blocking sampler reads machine-wide CPU usage and available
physical RAM every second, without enumerating processes. The FIFO head must
have a `local_slots` permit, CPU below `adaptive_cpu_percent` (85 by default),
and available RAM >= max(`adaptive_memory_reserve_mb`, 10% of total RAM) plus
`adaptive_job_memory_mb` (both default 1024 MiB). Estimated concurrent local
compiler budgets (including this node's serving reservations) must also fit
total RAM minus the reserve. Starts are paced at
least one second apart to prevent simultaneous decisions against one sample.
These are admission estimates, not hard memory limits: a large compiler or
unrelated application can still consume more RAM after admission. No running
compiler is killed merely because pressure rises. Missing, invalid or telemetry
older than five seconds degrades to one local compiler at a time.

Remote-eligible submissions prefer eligible free peers regardless of upload
penalty. While no peer is free and local slots are full or resources are pressured, they recheck
remote capacity once per second before planning; ordinary safety, toolchain,
path and fallback checks still apply. Once a local-only/fallback job joins the
local queue, it is not re-delegated. Resource waits send existing wrapper
keepalives, do not consume compiler execution timeout, and cancel on wrapper
disconnect or node shutdown. Queue length uses the existing `Status.queue_len`;
queued/running activity remains visible. The sampler is tracked and joined
during shutdown. A dead/missing node retains ordinary direct fallback rather
than preventing compilation entirely. Separate data homes have separate queues;
use one home for shared admission.

The current `PROTO_VERSION` is 18 (build repository labels on served jobs).
The join-code history above describes the wire features through version 16.

## 5. Classifying a rustc invocation (wrapper)

Classification supplies typed local reasons to admission. Stable cache paths are planned from the original expanded invocation in both the wrapper and local fallback. If remote execution strips `-C incremental`, the local run keeps the original flag and the stripped invocation does not participate in the compile cache.

Expand `@argfile` arguments first (cargo uses them on Windows for long command lines; one argument per line, UTF-8).

Always local (passthrough, no node contact):
- `-vV`, `--version`, any `--print`, input `-` (stdin), no input file.
- Build-script compiler probes: invocations whose `--out-dir` or primary input lies inside `OUT_DIR` (e.g. `anyhow`, `thiserror`, `proc-macro2`, `autocfg` feature/type probes; CF-42).
- `--crate-type` contains `dylib`, `cdylib` or `staticlib`. Binary and test-harness invocations stay local unless their explicit emit list contains only `metadata` and/or `dep-info`, or they satisfy the opt-in executable profile below; omitted emits imply linking.
- `--emit` contains anything besides `dep-info`, `metadata`, `link`.
- `-C incremental=...` unless `config.toml` `remote_incremental = "strip"` (then the flag is removed for the remote run; P1 default `"local"`).
- Any `-C` key outside the allow-list (CF-19): `opt-level`, `debuginfo`, `debug-assertions`, `overflow-checks`, `codegen-units`, `panic`, `strip`, `lto`, `embed-bitcode`, `split-debuginfo`, `metadata`, `extra-filename`, `prefer-dynamic`, `target-feature`, `target-cpu` (not `native`), `relocation-model`, `code-model`, `force-frame-pointers`, `force-unwind-tables`, `symbol-mangling-version`, `link-dead-code`, `linker`, `linker-flavor`, `link-arg`, `link-args`, `no-vectorize-loops`, `no-vectorize-slp`. That is what cargo passes for its profiles (checked against `cargo build -v` of `tests/fixture`) plus the code-generation switches users put into `RUSTFLAGS`. `instrument-coverage`, `llvm-args`, `remark`, `passes`, `save-temps`, `ar`, `dlltool` and every future key stay local until they are added on purpose.
- `-C target-cpu=native`, `-C profile-generate`, `-C profile-use`, `-Z` flags not on the allow list (P1 allow list: empty), `--sysroot`, unknown flags that take a path.
- With the submitting node's `proc_macro_policy = "strict"`, any crate whose recorded dependency closure contains a proc-macro library (section 16). This check runs before cache lookup, even when caching is off.
- Crate-type `proc-macro` or jobs with a proc-macro dependency when no same-host peer is available (the wrapper or dependency-closure preparation marks the job `needs_host = true`). The executor independently refuses a different host when the flag is set, the invocation builds a proc macro, or a shipped input has a dynamic library extension that can contain a proc macro.
- Path in a `config.toml` `local_only` prefix list.

Remote-eligible: `--crate-type lib|rlib|proc-macro`, emit subset of
`{dep-info, metadata, link}`. Additionally, a single `bin`, or a `--test`
invocation whose single effective crate type is `bin`, `lib` or `rlib`, can
emit only `metadata` and/or `dep-info`. With no crate type, the effective type
is `bin` (including Cargo's test-harness spelling); the original arguments are
preserved. Empty emit kinds, unknown types and binary/library mixtures are
refused. Repeated emit flags are checked conservatively: any `link` request
keeps a binary or test local even if another flag requests metadata.

These invocations retain ordinary incremental, input, environment, proc-macro,
timeout and output validation. They do no final linking or test execution on
the peer. Rustc's binary/test `.rmeta` outputs can be empty: the wrapper requires
publication of each planned file and its dep-info before acceptance, without
using their size as evidence of completeness. Metadata is normally named
`lib<crate><extra>.rmeta` and dep-info `<crate><extra>.d`; explicit output paths
use the same artifact plan. Binary/test outputs are never entered as extern
library products in the dependency graph. Exact-path result caching uses the
original type, `--test`, emit flags, inputs and environment in the existing key;
worktree sharing stays restricted to plain `lib`/`rlib` jobs. Protocol 14 prevents
newly eligible jobs from being sent to older peers. The wire shapes and result
cache format are unchanged.

**Vectorization switches.** Ordinary library jobs may carry
`-C no-vectorize-loops` and `-C no-vectorize-slp`, separately or together.
These stable switches disable LLVM optimization passes without reading extra
files, invoking another program or adding outputs. The shared argument grammar
handles separate and attached `-C` and `--codegen` spellings, preserving their
order and text. The classifier and executing-peer guard independently reject
any explicit value, including an empty `key=`, as rustc 1.100 does. Mapped paths
cannot occupy these value positions. The existing output, dependency, target,
environment and proc-macro restrictions still apply; the controlled executable
profile's separate allow-list is unchanged.

The CF-28 authenticated two-node regression compares complete `.rlib`, `.rmeta`
and dep-info hashes with independent local rustc runs at identical client paths
for each switch and their combination. It checks exact replay and verifies that
changing the switches or source forces a new peer compilation. Original flag
spellings remain in the existing result key; no wire or cache-format change is
needed. This evidence covers loopback Rust 1.100 on the test host; it does not
measure performance or validate arbitrary LLVM options.

**Controlled executable linking.** `remote_linking = false` is
the default. Opting in on submitting and executing nodes enables a controlled
profile for binaries and test harnesses with recorded ordinary Rust dependencies on Rust 1.100.0
x86-64 Windows MSVC. It requires the bundled `rust-lld.exe`, no incremental
state or debug information, explicit dep-info/link outputs and exactly
`/Brepro` and `/DEBUG:NONE` as additional linker flags. Explicit structured
`.rlib`/`.rmeta` externs are admitted; name-only externs, proc-macro consumers,
custom native search paths, source remaps and unsupported codegen options stay
local. Both nodes must opt in; restart nodes after changing this configuration.
`LIB`, `LIBPATH`, `LINK`, `_LINK_` and `RUSTC_BOOTSTRAP` must be absent in the
submitting and executing processes. MSVC discovery's empty inherited `LIB`
entry is excluded from the explicit search list on both ends.

Each end resolves its own installed compiler and MSVC library roots. A bounded
content fingerprint includes ordered library roots, compiler/linker binaries and
target sysroot files; same-size file edits invalidate it. Jobs carry only the
fingerprint, require the same host and bypass result caching and retention.
The executor rechecks the fingerprint before compilation, selects its own
verified linker and collects a bounded rust-lld reproduction archive. Before
releasing artifact notices, it verifies that opened libraries match the profile
or the content hashes of shipped Rust dependency rlibs
and objects belong to the job sandbox. It accepts only the planned executable
and dep-info outputs, preserving ordinary authenticated transfer, publication,
cancellation and counted local fallback. Fingerprints are freshly read rather
than accepted from timestamp-only caches; profile verification precedes opening
the wrapper IPC connection. An unavailable verified linker is refused, never
replaced by a default linker. The archive and input materialization remain inside
the owned job directory and are cleaned up after execution.

Executable artifact-contract prerequisite (Batch 3): the classifier validates
an exact, complete, bounded output plan. The executor and submitting node each
reconstruct that plan from the invocation, without trusting a peer output manifest
or adding a wire field. Plans require 1–64 normalized file destinations, with
dep-info included when requested; mixed path styles, roots, file/directory overlap
and Windows case/normalization collisions are refused. The existing sandbox
collision-key policy supplies conservative normalization checks. Before execution
or receipt, outputs must lie below the invocation's output directory and must not
collide with primary or shipped inputs.

Each planned destination may be announced once. Unexpected companions and repeated
announcements (including identical bytes) are refused before staging; aliases of
an expected Windows filename do not authorize an extra output. The executor
requires all planned outputs before a successful Exit. Independently, the submitter
requires all transfers to finish and the full set to be present before offering
any publication or artifact notice, including dep-info labeled early. Failed,
incomplete, interrupted or ambiguous results drop their owned staging files and
use the existing counted fallback. Publication remains wrapper-owned and atomic
per file; a filesystem publication failure can still require a local overwrite.
Failed-link artifact notices are discarded while diagnostic lines remain.
Library/proc-macro pipelining remains unchanged. Regressions cover failed, incomplete,
duplicate, case-alias and PDB/LIB/EXP results, staging cleanup and complete-set
publication ordering, plus bounded plans and input/destination collisions.
This is artifact-set enforcement, not a PE/PDB content validator: debug/export
profiles remain local, executable result caching stays disabled, and TLS, process
ownership, cancellation and timeouts are unchanged.

Debug/companion investigation (Rust 1.100.0, LLVM 23.1.5):
`pwsh -NoProfile -File scripts/probe-msvc-debug-companions.ps1` independently
builds binary/test pairs in submitter/worker directories and retains a JSON
manifest and all files under a unique temporary directory. Add
`-RequireEquivalent` for a readiness gate that currently fails intentionally.
The no-debug control has identical executables and mapped dep-info. Removing
`/DEBUG:NONE` even at `debuginfo=0`, or selecting `debuginfo=2` and `/DEBUG:FULL`,
produces differing executable/PDB bytes. PDBs retain physical worker output,
link-command and object paths, including rustc's random temporary `symbols.o`
directory. Source remapping and `/PDBALTPATH:probe.pdb` do not remove them; the
PE CodeView path is already a basename in this installation. Returned programs
and tests run locally, which proves neither source-level debugging nor PDB
equivalence. The probe records CodeView evidence, not structural PDB validation.

An explicit `/EXPORT:probe_export` with no debug emits `probe.lib` as well as
the executable and dep-info on this lld (no EXP observed); those files happened
to match across directories, but no import-library consumer has been validated.
This is not a supported profile. Debug flags, PDB overrides, exports/import-library
flags, split debug info and saved temporaries remain local. Unexpected PDB, LIB
or EXP outputs remain rejected, before the proc-macro scan exemptions can apply.
Future expansion needs deterministic/canonical object and linker debug records
without mutating opaque PDB bytes, explicit bounded artifact plans and validators,
per-file atomic publication of the whole required set before Cargo notices,
matching PE/PDB identity, and a local debugger/import-library consumer fixture.
No guards, cache policy or wire version are relaxed by this investigation.

Final links use the dependency graph's verified linking closure, including recorded
sibling rlibs for transitive pipelined rmeta dependencies. Unknown, missing or changed
records fall back locally; a proc macro anywhere in the closure stays local regardless
of the general proc-macro policy. During materialization the executor inspects bounded
rlib archives and admits only metadata (`lib.rmeta`/`lib.rmeta-link`), archive indexes/name tables and Rust codegen-unit
objects (`.rcgu.o`), rejecting bundled native objects/archives, thin archives and unknown
formats. The compiler library structurally checks each codegen object as standard
AMD64 COFF: at most 256 MiB, 4096 sections, one million symbol slots and one
million relocations, and a 16 MiB string table, with bounded names,
section/symbol/relocation ranges and auxiliary symbol counts. Headers and file-backed ranges must not overlap; missing data,
invalid relocation references and nonempty `.drectve` payloads are refused, even
when the section name comes from the string table. Bigobj/import objects, PE
images, extended relocation counts and obsolete line records stay local. Archive
name boundaries, duplicate members and padding are checked within the existing
archive budgets. These checks establish structure, not the origin of a renamed
object or completeness of its native dependencies. Dependency hashes authorize
only `.rlib` linker inputs, never `.lib` inputs.
Source-level native link attributes still require libraries from the verified installation.
No wire fields or protocol version change is needed: existing hashed inputs carry the closure.

**Broader native-input probe (not admission).** Run
`pwsh -NoProfile -File scripts/probe-msvc-native-inputs.ps1` on the pinned Windows
x64 host with Visual Studio C++ tools. Every owned compiler/linker/tool/test child
has a 120-second bound. A unique temporary evidence directory retains the rlibs,
COFF directive/member listings, linker reproduction archives, diagnostics and JSON
report. The probe bundles a single `/O2 /GS- /Brepro` C object into an rlib, copies
that exact rlib to the worker directory, and independently links binaries/tests
with the controlled no-debug flags. On Rust 1.100.0 and this installation's MSVC
tools, plain objects yield byte-identical executables, mapped dep-info and passing
returned programs/tests. This does not prove arbitrary COFF input coverage.

The counterexample bundles an object with `.drectve /DEFAULTLIB:companion.lib`.
Both sides receive identical rlib bytes; the submitter alone has the companion.
Its links succeed, the worker links fail, and rustc dep-info does not name the
companion. `-RequireReady` deliberately fails this readiness gate. The executable
rlib guard still rejects both plain and directive-bearing native members; the
regression is mutation-tested against admitting `native.obj`. Supporting even a
narrow COFF subset still requires complete content-addressed input planning and
provenance checks for bundled/extracted members in the reproduction archive.
The bounded standard-AMD64 structural check above is an implemented prerequisite;
it refuses all nonempty directives rather than resolving requested libraries or
files. It does not validate broader COFF variants or complete native closure.
A filename or sandbox location alone establishes none of these. No native archive/search flag, proc-macro or debug-companion admission,
cache policy or protocol changes are made. The authenticated loopback chain
additionally calls `GetCurrentProcessId` via a source-level `kernel32` import;
this exercises the existing verified SDK profile, not user-supplied libraries.

**Staticlib investigation (not admission).**
`pwsh -NoProfile -File scripts/probe-msvc-staticlib.ps1` requires the pinned
Rust 1.100.0 x64 MSVC host and installed Visual Studio tools. It clears inherited
`LIB`, `LIBPATH`, `LINK`, `_LINK_` and `RUSTC_BOOTSTRAP` for its children, bounds
each owned process to 120 seconds and retains a unique temporary evidence tree:
archive/member listings, native directives, assembly/consumer diagnostics,
per-artifact hashes, native-static-libs diagnostics and a JSON report. This is
an independent compiler experiment, not a farm submission or Cargo bootstrap.

With dep-info/link, no debug, panic=abort and the controlled linker flags, rustc
emits `probe.lib` and `probe.d` (no PDB/EXP observed). Independently assembled
Rust-only and single plain-COFF archives match byte-for-byte across directories;
mapped dep-info and assembly diagnostics match. A fresh submitter-side directory
receives only the worker archive. A local Rust C-ABI consumer links and runs,
producing the same executable bytes as the independent local archive consumer.
That tests the installed Rust consumer environment, not arbitrary C/C++ drivers.

The counterexample bundles a COFF member requesting `/DEFAULTLIB:companion.lib`.
Both archive assemblies succeed and produce identical bytes even though only the
submitter has the companion. Archive membership and dep-info omit it; the local
consumer succeeds and the returned-only consumer fails to find `companion.lib`.
Thus successful archive assembly, archive hashing, native-static-libs output and
dep-info do not establish complete consumer/native closure. `-RequireReady`
deliberately fails. No staticlib profile is admitted, including metadata-only
requests or attempts to borrow the executable profile. An authenticated two-node
loopback regression delegates a Rust dependency but keeps archive assembly local
on clean rebuilds, with no unused remote attempt and result caching disabled.

The executable rlib guard now supplies a bounded archive/standard-AMD64 COFF
structural prerequisite and rejects nonempty directives, including renamed
`.rcgu.o` members. It does not validate staticlib assembly or admit native members.
Staticlib admission still requires validation for its declared archive/COFF
profile and content-addressed provenance for all bundled/extracted members and
transitive native inputs, an explicit archive-assembly/tool/environment profile (not merely
the final-link reproduction contract), complete bounded artifact publication,
diagnostic/path equivalence, and independent local consumer tests using the
declared native library set/SDK and supported driver. Unsupported directives,
native search/environment, debug/LTO/target variants and unknown inputs must stay
local; staticlib results must remain out of caching until its key and artifact
coverage are separately verified. No protocol or production guards change here.

**Cdylib investigation (not admission).**
`pwsh -NoProfile -File scripts/probe-msvc-cdylib.ps1` requires pinned Rust
1.100.0 Windows x64 MSVC and Visual Studio C++ tools. Like the staticlib probe,
this is an independent compiler experiment, not a farm job or Cargo bootstrap.
It clears inherited `LIB`, `LIBPATH`, `LINK`, `_LINK_` and `RUSTC_BOOTSTRAP`,
bounds each owned child to 120 seconds, and retains unique temporary evidence:
DLL headers/imports/exports, build/load diagnostics, artifact hashes and JSON.

With dep-info/link, panic=abort, no debug, bundled rust-lld, `/Brepro` and
`/DEBUG:NONE`, observed outputs are `probe.dll`, `probe.dll.lib` and `probe.d`;
no EXP or PDB is emitted. The exported C-ABI function is inspected. Independent
Rust-only and plain native-COFF controls produce identical DLL/import-library
bytes, mapped dep-info and diagnostics. Only worker outputs are copied to a
fresh returned directory. Local Rust C-ABI import-linked consumers and explicit
`LoadLibraryExW`/`GetProcAddress` consumers run there and produce identical
executable bytes to independent local consumers. Runs from unrelated working
directories test executable-directory resolution and explicit absolute DLL paths.
The loader uses `LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32`
(0x1100), deliberately excluding cwd/PATH from dependency search.

Exact blocker: both sides can link identical DLLs using identical
`companion.dll.lib` bytes while only the submitter has `companion.dll`.
The runtime DLL is absent from dep-info, although the DLL import table names it.
The explicit loader fails with error 126 in the returned directory even with
the companion present in cwd; supplying the companion beside the returned DLL
restores both import-linked and explicit-loader execution. Successful linking,
import-library hashing, output equivalence and dep-info do not prove runtime
closure, content identity or loader policy. `-RequireReady` deliberately fails.
This is one-machine installed-SDK evidence, not arbitrary C/C++ driver support,
cross-machine runtime equivalence, or support for other loader configurations.

No cdylib admission, cache or wire changes are made. Classifier and independent
peer guards still reject cdylib, including forged executable profiles and
metadata-only requests. A mutation-tested regression rejects broadening the
executable profile to cdylib; authenticated loopback clean builds delegate only
its Rust dependency, with no unused remote attempt and caching disabled.
Admission needs complete bounded output planning/atomic publication for the
declared DLL/import/export/debug profile, verified native/COFF/directive and
transitive DLL provenance, explicit supported runtime/loader search policy,
independent peer enforcement and counted safe fallback. Delay imports,
forwarded exports, native dynamic loading, debug/LTO/target variants and unknown
inputs remain unsupported, not inferred safe from these controls.

**Rust dylib investigation (not admission).**
`pwsh -NoProfile -File scripts/probe-msvc-dylib.ps1` is a separate bounded
Rust 1.100.0 Windows x64 MSVC compiler experiment, requiring Visual Studio C++
tools. It clears the same inherited linker/bootstrap environment as the cdylib
probe, bounds owned children to 120 seconds, and retains JSON, compiler/runtime
hashes, DLL headers/imports/exports, artifact hashes and build/load diagnostics.
This is direct rustc evidence, not Cargo bootstrap, farm execution or a portable
Rust ABI contract. No production, cache or wire admission changes are made.

Controls use bundled rust-lld, `/Brepro`, `/DEBUG:NONE`, no debug, dep-info/link,
and panic=unwind (the installed dynamic std runtime uses unwind). The observed
output set is DLL, DLL.LIB and dep-info, without EXP/PDB; the DLL exports Rust
metadata. Rust-only/static-std, dynamic-std and dynamic Rust-dependency variants
have equal import-library bytes and mapped dep-info/diagnostics, but **unequal
DLL bytes**, even with worker-to-local source-path remapping. Equivalence is
recorded, not waived or repaired by normalizing arbitrary binary differences.
The static-std DLL loads but a normal std-using Rust consumer is rejected with
duplicate-runtime dependency diagnostics. Dynamic variants return a Rust `String`
across the dylib boundary; independently built local and returned consumers have
equal executable bytes and run locally from an unrelated working directory,
only after the exact runtime companions are supplied next to the executable.

Restricted absolute `LoadLibraryExW` (0x1100, excluding cwd/PATH) initially fails
with error 126 for dynamic variants. The std DLL is absent from dep-info; adding
std alone still fails for the Rust-dependency variant until its exact dep DLL is
provided. A same-source/API dependency rebuilt with a different `-Cmetadata`
identity is rejected by rustc (E0460/E0463). This is a crate-identity negative
control, **not** a mismatched-compiler-version experiment. Only the pinned local
compiler/installed runtime is exercised; cross-version, cross-installation,
cross-machine ABI/runtime compatibility and non-Windows install names/rpaths
remain unproven. The report keeps `ready=false`; `-RequireReady` fails explicitly.

Classifier/independent peer guards continue to reject dylib, including forged
executable profiles and metadata-only requests. A regression fails when the
executable eligibility guard is mutated to allow dylib; authenticated loopback
clean rebuilds delegate only its rlib dependency, without unused remote attempts
and with caching disabled. Admission requires verified Rust compiler/metadata,
panic/runtime and dependency-format compatibility; complete hashed transitive
runtime/native closure and declared loader search policy; bounded artifact
planning/atomic publication; DLL/diagnostic equivalence and independent peer
enforcement with counted fallback. Neither matching import libraries nor a
successful local Rust consumer establishes these gates. Unknown native/dynamic
loads, debug/LTO/target variants and arbitrary Rust ABI compatibility stay local.

The two-node loopback fixture builds a two-library transitive chain and compares the returned executable with an independent
local Cargo build, relays diagnostics, runs its test harness locally, checks Cargo
freshness, proves clean rebuilds recompile instead of hitting a result cache, and
checks counted fallback when the executing node disables linking. A relocated
same-version compiler installation produces identical binary and test executables;
changing or removing its linker invalidates the profile. Unit tests also cover
same-size native-library changes, foreign linker inputs and profile/policy
mismatches. These checks use Windows x64 MSVC and the installed SDK on one physical
machine; equivalence between different SDK contents is intentionally refused.

The independent physical-machine gate is specified in
[MSVC-MACHINES.md](MSVC-MACHINES.md). `scripts/validate-msvc-machines.py` runs a
bounded offline two-library binary/test fixture against an independent local
baseline at identical paths, preserving SHA-256 input/executable/dep-info hashes,
structured diagnostics, returned local execution and exact remote/fallback
counter deltas. It uses disjoint evidence and farm-home trees and pins the fixture
to the directly invoked Cargo and compiler from the profiled toolchain. The
`msvc-profile` example rechecks the live production profile before and after each
run, including ordered SDK/MSVC inputs. Automated evidence leaves the physical
gate pending. Operators must attest the mapping between the independent profiles,
physical assets and authenticated node identities, correlate fixture activity and
the executable-specific `executable linking disabled` refusal, and sign off in
both directions. The current environment has an advertised Windows peer but no
remote-management access to prepare and
inspect its isolated installation; this gate remains pending. Neither this harness
nor its tests change production admission or enable executable caching.

For a package with a recorded ordinary Rust dependency closure, set `remote_linking = true` in each node's
`config.toml` and use `[profile.dev]` / `[profile.test]` with `incremental = false`
and `debug = 0`. Explicitly select the active toolchain's bundled `rust-lld.exe`
through Cargo's target linker setting and use
`RUSTFLAGS = "-Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE"` for that build process.
Existing builds receive neither of these flags automatically. Source and
native-library verification has an upfront hashing cost, so this initial profile
establishes correctness and does not promise faster builds for small executables.

Arguments that carry paths and must be mapped (section 6): the input file, `--out-dir`, `-o`, `-L [kind=]path`, `--extern name=path` (and `--extern name` without path stays as is), `--emit kind=path`, `-C linker=` (absolute path is dropped on a remote of a different host or a missing file; bare name kept), existing `--remap-path-prefix FROM=TO` (FROM mapped), `-C link-arg`/`-C link-args` (kept verbatim; rustc hands them to a linker only for a proc macro, so for `lib`/`rlib` they are inert; for a proc macro the job is remote-eligible only when the argument holds no `/` or `\`, and the executor additionally needs the submitter's host triple).

The wrapper only handles a program whose file stem is `rustc`. `clippy-driver` (or any other driver behind `RUSTC_WRAPPER`) always runs locally: the peers have no such driver, and a remote `rustc` run would lint nothing.

**Clippy driver investigation (not admission).**

Run `pwsh -NoProfile -File scripts/probe-clippy-driver.ps1` with pinned Rust
1.100.0 and its Clippy component. Cargo compilation still uses the configured
crabfarm/inner wrappers. The real-driver regression runs five bounded cases:
warning and denied `clippy::needless_bool`, a denied lint supplied through
`CLIPPY_ARGS` (including Cargo Clippy's `__CLIPPY_HACKERY__` delimiter), and
`clippy::too_many_arguments` with configuration thresholds 1 and 3. Direct
Clippy and the real wrapper must match stdout/stderr bytes and exit status at
the same paths. A plain-rustc negative control succeeds on the denied Clippy
lint: substituting rustc silently loses enforcement. A listening authenticated
IPC fixture sees zero `Submit` messages. Temporarily allowing Clippy through
the wrapper's non-rustc guard makes this regression fail (five submissions).
On Windows x64 with rustc 1.100.0 / Clippy 0.1.100, commit
`0ef1bc386059596dada8fb65b50425aab2ea637a`, observed exits are respectively
0, 1, 1, 1 and 0. This is local fallback evidence, not remote diagnostics equivalence. The
test clears inherited compiler/Clippy/Cargo/farm overrides and has a 120-second
timeout for each owned child. The script bounds its Cargo child to ten minutes,
retains JSON diagnostics and exit statuses, and inventories driver/compiler
hashes and adjacent DLL hashes on Windows. The DLL inventory is not a verified
dynamic-loader closure. `-RequireReady` deliberately fails after recording evidence.

There is no complete safe remote slice in the current contract:

- `ToolchainId` describes rustc release/commit/host, not the installed Clippy
  component. `JobSpec` has no distinct driver identity/capability; the peer's
  `exec/process.rs` starts `toolchain.rustc` unconditionally. Merely lifting the
  wrapper guard would therefore execute the wrong program. Admission needs an
  explicit authenticated driver choice, verified installed driver/component and
  host runtime/sysroot identity, independent peer validation, and fail-local
  handling of missing/mismatched installations. Do not accept a client executable
  path as permission to execute arbitrary transferred programs.
- Exact lint inputs include expanded rustc/lint arguments, `CLIPPY_ARGS`,
  configuration discovery (`CLIPPY_CONF_DIR`, `clippy.toml`/`.clippy.toml`, ancestor
  lookup and absence), lint-relevant Cargo metadata and environment, source and
  dependency/proc-macro closure. These are not currently a declared Clippy input
  contract. Configuration edits or newly appearing nearer config files must
  invalidate collection and results; environment must be typed, validated and
  mapped rather than forwarding arbitrary driver controls. `CLIPPY_CONF_DIR`
  can currently be explicitly forwarded as an untyped value: that alone neither
  transfers configuration nor makes it safe for peer execution.
- Execution and cache identity must distinguish driver/component, configuration
  bytes/search policy, environment, lint arguments and diagnostic format. Verify
  warning/error JSON and rendered diagnostics, paths, stdout, exit codes and
  artifacts on actual authenticated peers, including missing config/component,
  version skew, denied lints and local retry without duplicate diagnostics.
  Cargo Clippy orchestration (including dependency lint suppression), fix mode,
  arbitrary custom drivers and cross-host equivalence are not established by
  these five direct-driver cases.

No wire, cache, classifier or peer admission is changed. Clippy remains local,
retaining its original driver, arguments, inherited environment and configured
inner wrapper; adaptive mode may queue it as `NonRustcDriver`. Driver bypass
still does not create dependency-graph records.

**Custom target investigation (not admission).**

Run `pwsh -NoProfile -File scripts/probe-custom-target.ps1` with pinned Rust
1.100.0 on Windows x64 MSVC. Each owned rustc child has a 120-second timeout;
evidence is retained outside the checkout. The normal stable compiler rejects
a custom JSON target as unstable. Only explicitly marked experimental rustc
children receive process-local `RUSTC_BOOTSTRAP=1` and `-Zunstable-options` to
export the built-in host specification and investigate its JSON derivative.
This is not a supported stable profile or a Cargo bootstrap bypass; no persistent
environment or toolchain installation changes are made. Compiler/linker override
environment is cleared for these children.

Observed with rustc 1.100.0, commit `0ef1bc386059596dada8fb65b50425aab2ea637a`:
editing `features` at the same JSON path changes both its SHA-256 and `--print
cfg` output (`sse4.2` appears). A normal library metadata build against this
derived target cannot use the installed built-in target's std. An experimental
`no_core` entry with minimal language items bypasses std/core solely to reach
linker selection: setting the JSON `linker` to an absent absolute executable
causes a linker-not-found error naming that tool. This demonstrates a referenced
tool dependency, not a successful link, relocated compile or output equivalence.
The script checks these observations and writes a report; `-RequireReady`
intentionally fails after saving it.

Current safety boundaries remain unchanged:

- Classifier rejects `.json` or slash/backslash target values with typed
  `CustomTarget`; independent peer argument validation also rejects plain and
  structured target paths. Regression cases cover attached/separate options,
  relative/absolute paths and forged mapped paths. Disabling custom-target
  detection makes both classifier and peer regressions fail. `RUST_TARGET_PATH`
  is denied even when explicitly requested/accepted for forwarding.
- Bare custom names are not resolved/parsed by the classifier. Installed-target
  matching and the job compiler's built-in `--print target-list` cache gate are
  separate checks; custom names/paths never become result-cacheable. Tests query
  custom paths before and after same-path file edits and verify they remain
  non-built-in and unsupported by installed toolchains, without invoking rustup
  installation. This proves exclusion, not content-keyed invalidation support.
- There is no target JSON parser/input collector or tool-reference validator.
  `JobSpec.target` is a string; `ToolchainId` is rustc release/commit/host, not a
  custom spec or target-specific sysroot identity. Existing input hashes only
  cover collected inputs, not arbitrary target references. A built-in-looking
  target name is not a content identity for a JSON override.

Before admission, define a compiler-version-specific schema/feature policy and
hash the actual resolved spec bytes, not just a name/path. Preserve or explicitly
reject name discovery through cwd/`RUST_TARGET_PATH`, relative references and
search-order/absence changes. Enumerate, validate, collect and hash referenced
linker/tool binaries, runtimes, link scripts, pre/post-link objects and library
search inputs (including target-embedded arguments, response files and SDK
dependencies); reject unknown/path-bearing fields and command execution outside
the supported tool profile. JSON byte hashing alone cannot verify this closure.
Require compatible compiler backend, host tools and target std/core/sysroot
artifacts, explicit authenticated protocol representation and independent peer
guards, target-derived artifact naming/plans, and cache identity/invalidation
for every declared input/tool. Test authenticated local/peer diagnostics, exits,
outputs, consumers and dependency changes, with fail-local behavior for missing,
changed or incompatible resources. No such complete slice is established here;
there are no wire, cache or admission changes.

The executing peer does not trust the wrapper (CF-8): `guard.rs` re-checks the whole argument list with the same flag parser as the classifier and refuses the job (`Error`, the submitter runs locally) when a path-carrying flag (`--out-dir`, `-o`, `-L`, `--extern name=`, `--emit kind=`, `-C linker=`) holds anything but a structured path or a safe relative path (no root, drive, `..`), or when the list contains `@file`, `-Z`, `--sysroot`, `--print`, `-C incremental`, a `-C` key that is not on the allow-list of section 5 or whose value is a path, `-C link-arg(s)` of a proc macro from another host or with a path separator, `target-cpu=native`, crate/output combinations outside the shared eligibility rules above, an `--emit` kind outside the allowed set, a second input, or an unknown flag with an absolute path attached.

Target: if no `--target` is given, the wrapper adds `--target <client host triple>` for the remote run (a remote of another OS would otherwise build for its own host). Cargo's sysroot detection is not affected because the explicit target equals the default.

## 6. Paths

- `ClientPath`: an absolute, normalized path string as seen on the submitting machine plus its style (`Windows` or `Posix`). Windows paths: drive letter uppercased, `\\?\` prefix removed, separators `\`.
- Sandbox mapping on the executing peer, job root `R = <data>/jobs/<job dir>/r` (CF-29: the job dir is 12 hex characters of a hash over the owner node id and the job id and the root is one letter, so a sandboxed path adds only about 25 characters to the client path and stays below the Windows MAX_PATH; the data directory is resolved through symlinks on Unix, so the remap prefix and the output scan match the real path rustc prints, e.g. macOS `/var` → `/private/var`):
  - Windows `C:\a\b` → `R/C/a/b`; UNC `\\server\share\a` → `R/UNC/server/share/a`.
  - Posix `/a/b` → `R/_/a/b`.
  - Mapping is a pure function in both directions; tests cover round trips.
  - Every component of a client path is validated in `ClientPath::parse` and again in `SandboxMap::to_sandbox` (CF-7): no `:`, `\`, `/`, control characters or `<>"|?*`, no trailing dot or space, no `.`/`..`, no reserved device names (`CON PRN AUX NUL COM0-9 LPT0-9 and the superscript forms COM¹ ² ³ LPT¹ ² ³`, with or without an extension). The strictest (Windows) rules apply to both styles because a Posix client path is also mapped on Windows peers. A path that fails is not remote-eligible (the wrapper runs locally); on the peer `to_sandbox` returns `None` and the job is refused. The sandbox path is built from validated single names and checked to lie strictly below the job root.
- Relative paths stay relative; rustc runs with `cwd` = mapped client cwd. When client and worker use different path styles, only known relative path arguments (crate source, output, search and extern paths) are adapted. The executor remaps the primary source to its original spelling and the known Rust module paths to the client spelling, then returns dep-info with client separators, preserving escaped spaces and environment dependency comments. Cross-style source validation examines Rust tokens, ignoring comments, string contents and native builder `.include(...)` calls. Literal basename `include!("bindings.rs")` paths preserve the same spelling and are accepted; top-level directly attributed inclusions disabled by Cargo feature cfg are ignored. Imports/aliases of `include`, computed paths and directory-bearing inclusion literals still trigger counted local fallback because `file!()` can expose mixed separators. Unknown cfg predicates remain conservative. Exact source remaps use a job-owned UTF-8 rustc response file (one argument per line), allowing up to 4096 mapped Rust inputs and a 1 MiB remap budget without hitting Windows' command-line limit. Arguments containing line breaks, explicit remap flags, invalid Rust token streams and jobs beyond those bounds trigger counted local fallback. The worker relays static cross-style refusal reasons through the existing error frame; the submitter logs only recognized reasons, never arbitrary peer error text or underlying job data. Files named inside Rust source are still resolved by rustc; paths or reads the sandbox cannot supply fall back locally.
- `--remap-path-prefix`: for each drive/root that appears in the job, add `--remap-path-prefix <mapped root>=<client root>` **before** the user's own remap flags (rustc applies the last matching flag, so the user's flags still win).
- **stderr rewriting**: every stderr line (JSON diagnostics and rendered text) has mapped prefixes replaced by client prefixes; for a Windows client, `/` after a replaced prefix in the same path token is converted to `\` (best effort; JSON strings are rewritten after parsing, not by raw text replace).
- **dep-info (`.d`) rewriting**: output `.d` files are rewritten to client paths before they are written locally (cargo fingerprints from them). Escaped spaces (`\ `) are preserved.
- Environment values that start with a mapped job path are mapped (`OUT_DIR`, `CARGO_MANIFEST_DIR`, `CARGO_MANIFEST_PATH`, `CARGO_TARGET_TMPDIR`, `CARGO_BIN_EXE_*`, `CARGO_RUSTC_CURRENT_DIR`).

## 7. Toolchains

A compiler identity and its target must match within the same installation. Resolution checks all matching installations before starting any install. Short compiler, Cargo and Git probes drain their output under byte and time limits, including time spent waiting for the pipes to close.

- `ToolchainId { release: String, commit_hash: String, host: String }` from `rustc -vV` (`release`, `commit-hash`, `host`). The executing peer must have a toolchain with the same `release` and `commit_hash`; its own `host` may differ (P2/P3).
- The submitting node caches `rustc -vV` per rustc path + file size + mtime.
- Executing peer resolves the toolchain via `rustup toolchain list` and each installation's `rustc -vV`, cached. When several installed toolchains share the release and commit, it selects one that also has the requested target. On macOS the node looks in the user's Cargo `bin` directory (honoring `CARGO_HOME`) before falling back to PATH, so the standard per-user rustup install works for a LaunchAgent without the login shell's PATH. When the `rustc` proxy is unavailable on PATH, the node advertises the host of the first discovered toolchain. Missing: if `auto_install = true` (default), run `rustup toolchain install <spec> --profile minimal --no-self-update` in the background, where `<spec>` = `release` for stable/beta, `nightly-<commit-date + 1 day>` for nightly (verified by commit hash after install). Missing target: `rustup target add --toolchain <name> <target>`. While installing, the peer reports the toolchain as not installed, so jobs run elsewhere. The toolchain id and target come from a peer and are validated before any rustup call: release `^\d+\.\d+\.\d+(-beta\.\d+|-nightly)?$`, commit date `YYYY-MM-DD` and an existing date, commit hash 40 lowercase hex, target `^[A-Za-z0-9_.-]{1,64}$` not starting with `-`; anything else is refused without a download. At most `max_auto_toolchains` (default 4) toolchains are installed by the node itself (the names are kept in `auto-toolchains.toml` in the data directory); a further request is refused. If the installed build's commit hash does not match, the node runs `rustup toolchain uninstall <name>` for the toolchain it just added (only that one) and remembers the (spec, target) as failed; the failed set keeps the 64 most recently used entries.
- Rustup child processes have a 30-minute timeout and are recorded by PID; only those are ever killed.

## 8. Blob store and inputs

- Content addressing: BLAKE3 of the plaintext, 32 bytes. Transfer: zstd level 3, 1 MiB chunks.
- **Inputs of a job**:
  1. Source files: all regular files under the package directory (`CARGO_MANIFEST_DIR`, or the input file's directory when not set), skipping `target/`, `.git/`, any directory starting with `.` at any depth, every file starting with `.` directly in the package directory (`.env`, `.npmrc`, `.netrc`, ...: credentials and local settings that rustc never reads; CF-19; dot-files deeper down are source and are sent), and files over 256 MiB. Hard cap: 2 GiB total including generated files, native libraries and dependency artifacts, else local. Required `OUT_DIR` files, static native libraries and dependency artifacts over 256 MiB also force local execution, matching the network blob cap. Size-cap logs distinguish a single oversized input from an oversized total, report actual and limit sizes in bytes, and identify dependency-triggered overflow; both retain the wire/activity reason `TooLarge`.
  2. `OUT_DIR` contents (recursively) if set. Generated `.rs` files in `OUT_DIR` are checked on non-comment lines for embedded local paths (`CARGO_MANIFEST_DIR` / package dir or `OUT_DIR`, e.g. `khronos_api` build scripts); if found, the job runs locally so a peer never tries to read a submitter path outside its sandbox (CF-43).
  3. Dependency libraries: every file passed with `--extern`, plus the **transitive closure** that rustc finds through `-L dependency=` (it needs the metadata of indirect dependencies, and proc macros re-exported by a dependency, e.g. `serde` re-exporting `serde_derive`). The closure comes from the node's **dependency graph** (`depgraph.rs`): for every submitted remote-eligible rustc invocation (local or remote) and supported tracked incremental library, the node records `produced library file → its --extern files` (keyed by client path, with size and mtime). The entry is created as *pending* when the wrapper submits and stamped when the invocation ends, so a pipelined dependent that starts when the metadata is announced already finds it; a pending entry older than 30 minutes is unknown. A failed invocation drops its entries. Tracked local libraries also require a verified artifact notice before their pending records can be used (section 4). Invocations that bypass the node are not recorded, so their dependents run locally. Closure = transitive walk of that map from the job's `--extern` files. For `--crate-type proc-macro` crates (which link), transitive `.rmeta` entries recorded during pipelined builds are promoted to their sibling `.rlib` path so proc-macro compilation on a peer has the `.rlib` format rustc requires; if that `.rlib` is missing or changed in `depgraph`, the job fails safe to local (CF-41). If any file in the walk has no current dependency record or changed since it was recorded, the job runs locally (and is recorded). Missing records can follow eviction, unsupported invocations such as Clippy, or builds that bypassed the node; diagnostics do not infer which cause occurred. If the closure contains a proc-macro library, the job gets `needs_host = true`.
      Completed dependency records also capture a streaming BLAKE3 content hash. Exact size/mtime matches remain the fast path; when only mtime differs (Cargo can rewind check-mode `.rmeta` timestamps after the wrapper exits), the node accepts the dependency only if its size and freshly verified content hash match the completed record. Missing, unreadable, size-changed or hash-changed files still force local execution. Hashing checks size/mtime before and after the read and fails closed on an observed concurrent change; it never learns a new baseline from a changed dependency. Diagnostics use the same validation. The versioned local `depgraph.bin` format preserves legacy entries without hashes: they remain valid only at their exact recorded stamps until rebuilt through crabfarm. Old executables treat the new format as an empty cache; the wire protocol is unchanged.
      The dependency graph has a nominal limit of 200,000 entries. Before a submission would exceed it, the node evicts expired pending records first, then the least recently produced or used completed records, freeing room for the new outputs plus a batch of 10% of the limit. Preparing an input snapshot marks its reachable completed records as recently used, including transitive linking `.rlib` siblings; it does not alter pending producer ownership or trust unverified files. Recency is in-memory only: after restart restored entries are ordered by recorded mtime until used. Pending producers within their 30-minute lifetime, incoming outputs, and their dependency closures (including recorded sibling `.rlib` files for linking) are protected. If protected records alone exceed the target, the graph temporarily exceeds its nominal bound; later submissions retry pruning. Eviction invalidates cached history only and never establishes trust in an artifact. It marks persistence dirty, so evicted completed records stay absent after reload. The persisted format and wire protocol are unchanged. Records missing after eviction, interrupted node operation, or builds bypassing the node still require a fresh build through crabfarm; existing files are not adopted.
   4. Explicit extra files: the submitter can add files for an exact package via
      `[[extra_inputs]]` in its own `config.toml` (section 12). The job needs a
      Cargo manifest directory containing its primary source. Each file is
      materialized at its normal mapped path and enters the manifest and exact
      result key with a fresh BLAKE3 digest. Worktree sharing is disabled for
      these jobs. A missing, unreadable, non-regular, aliased or oversized file
      forces local execution before cache lookup or dispatch. A declaration
      cannot name an output of the job or a file in its compiler output directory.
      Declared `.rs`
      files are also checked for embedded package, parent and `OUT_DIR` paths.
      Declarations cannot override `local_only`, `sensitive`, or the node's data
      directory boundary. Only the listed files are added; existing dep-info,
      sandbox-output validation and strict macro policy still apply.
   5. Native libraries: for each `-l [static=]name`, the file `name.lib` (msvc) or `libname.a` (others) found in `-L native=`/`-L all=`/`-L` directories.
- **Input size accounting**: the 256 MiB per-file and 2 GiB total limits apply to
  unique client paths staged in a job. A path found both by package/generated-input
  collection and by the verified dependency closure counts once, not twice;
  different paths still count separately even when their contents have the same
  blob hash. Deduplication never bypasses dependency-record verification or the
  per-file limit, and an input whose size changes while hashing is rejected.
- The submitting node caches file hashes by (path, size, mtime) so unchanged files cost no hashing.
- **Have/need**: the submitter sends the manifest (path, hash, size, executable); the peer answers `NeedBlobs [hash]` for blobs not in its store; the submitter streams those. Outputs a peer produced stay in its store (encrypted with the submitter's key), so dependency rlibs are almost never uploaded.
- **Input reuse accounting**: on the submitter, each remote attempt tracks the unique input hash/size set and the union of `NeedBlobs` requests. Conflicting sizes or unknown requests fail closed. Only the first `Started` publishes the attempt atomically: `input_jobs_started`, `input_jobs_reused`, `input_blobs_reused`, `input_bytes_reused`, `input_blobs_requested`, `input_bytes_requested`. Requested/reused bytes are uncompressed unique content, never an estimate of compressed traffic or of time saved. An upload that never reaches rustc Started contributes nothing; a compilation that later fails or retries still avoided that upload and counts. Keepalives, local runs and compile-cache replays do not count. `input_reuse_supported = 1` is always present, including at zero jobs; older nodes lacking it report unavailable. All counters reset with the node. Status, watch and cache stats show these separately from compiled-result hits; watch deltas reset on counter decreases. The companion shows both groups on Settings > Cache, with requested inputs on a separate row and an explanatory tooltip. Input quantities scale to GiB and TiB for large values.

- **Store**: `cache/<first 2 hex>/<hash hex>`, encrypted (section 3). LRU eviction above `cache_max_gb` (default 20). The input blobs of a running job are pinned from the moment its `JobRequest` arrives until it ends: `evict` skips them and a `remove` (the `no_retain` cleanup of another job) is deferred until the last pin is released. Pin admission and physical deletion share synchronization; eviction rechecks candidates under that synchronization immediately before deletion.

### Input preparation and sandbox cost investigation (Batch 5)

This slice changes no runtime behavior, input identity, wire format or eligibility.
The opt-in bounded node test uses the real compiler collector/hash cache, encrypted
blob store and sandbox path mapper, with 32 small source files, four data files,
one generated file and one explicitly added dependency stand-in: 38 paths,
1,146,904 logical bytes and seven distinct blobs. It runs three passes, performs
all discovery again, retains encrypted blobs and hashes, and writes a fresh sandbox
each time. Reproduce with:

```text
cargo test -p crabfarm-node --locked --lib exec::tests::input_cost::bounded_input_preparation_and_materialization_probe -- --exact --ignored --nocapture
```

One Windows x64 debug-profile run measured the following (milliseconds). These
are first/warm passes, not OS cold-cache measurements; fixture creation, mutation
checks and independent byte comparisons are excluded from the stage timers.

| Stage | First | Warm 1 | Warm 2 |
| --- | ---: | ---: | ---: |
| Collect package and generated files | 0.714 | 0.877 | 0.801 |
| Hash inputs | 6.542 | 2.347 | 2.292 |
| Owner-scoped have/need lookup | 1.272 | 1.843 | 1.805 |
| Read missing files and encrypted-store put | 268.689 | 0.014 | 0.013 |
| Store get: read, authenticate, decrypt, verify hash, touch | 277.545 | 276.601 | 280.472 |
| Create parents and write fresh mapped files | 15.137 | 16.957 | 15.422 |
| Delete sandbox | 7.182 | 6.930 | 7.242 |

The probe requires seven missing unique blobs initially and none thereafter,
checks every materialized byte, mutates each sandbox copy without changing its
retained blob, rejects wrong-key and wrong-owner reads, discovers an added source,
and invalidates same-size edits with changed mtimes in source, generated and
dependency inputs. Temporarily dropping the hash cache's mtime requirement made
the new regression fail on the first same-size edit; restoring it passed. It does
not establish stronger guarantees for same-size edits with preserved timestamps;
the existing stamp-cache policy is unchanged. The dependency stand-in is not a
valid rlib or a test of dependency-graph closure acceptance.

Inspection confirmed the submitter still enumerates the complete current input
policy before hashing; explicit declared inputs use fresh hashes. Executor
have/need uses owner-scoped blob presence, pins inputs through execution, and
materialization authenticates and verifies content before independent writes.
Production transport remains mutually authenticated TLS 1.3 with zstd/chunked
missing-blob transfer. This local probe sends no network traffic and does not
model compression, upload, compiler execution, portable-source/link validation,
async scheduling, cancellation or fallback. Existing authenticated loopback and
executor tests remain the coverage for those boundaries, not this stage model.

No additional optimization is justified yet. Existing warm hash/transfer reuse
already removes much of that work. Debug crypto cost on repeated synthetic
content cannot predict optimized representative builds; release-profile samples
and real per-attempt stage attribution are needed before choosing a target.
Deduplicating plaintext reads within a job requires a bounded memory policy,
unchanged per-path source/link checks and cancellation behavior. Retaining
plaintext across jobs additionally needs owner/key separation, pin/eviction and
`no_retain` lifetimes. Hard links or retained sandboxes risk cross-job mutation,
permissions and stale-file leakage. Smaller manifests require proof of future
reads (including newly added modules, generated files and proc macros), not old
dep-info. Persisted scan/hash shortcuts also need explicit invalidation under
replacement, filesystem timestamp behavior and concurrent changes. Physical
multi-host and Linux/macOS measurements remain outstanding. No timing threshold,
performance claim or reduced-read policy is introduced.

## 9. Running a job on a peer

1. Resolve toolchain; ensure target.
2. Materialize the sandbox: decrypt each input blob into its mapped path (hard links are not used; files are written). Create mapped `--out-dir` and `OUT_DIR`.
3. Build the argument list (mapped paths, added `--target`, added remaps, `-C incremental` stripped if configured), environment (forwarded variables from the job, mapped paths), `cwd`. On Windows, conservatively bound the final command line in UTF-16 code units, including the executable, quote/backslash escaping, separators and terminating NUL. When it could exceed CreateProcessW's 32,767-unit limit, use the same job-owned UTF-8 response file as cross-style source remaps (one argument per line, without shell quoting), even for a Windows client. Response-file arguments containing line breaks are refused rather than split into new arguments; the submitter falls back locally.
4. Spawn `rustc` of the resolved toolchain (direct path to the toolchain's `bin/rustc`, not the rustup proxy) with a node-wide **jobserver** (`jobserver::Client::new(slots_total)`, passed with `configure`) so codegen threads of all jobs share the peer's cores. A serving-capacity reload creates a jobserver for subsequent spawns; already spawned rustc processes retain their original shared jobserver through completion. During this transition the two generations can overlap, so the new codegen token budget fully converges when the old jobs finish. Serving-job admission itself changes immediately. Timeout: `job_timeout_min` (default 30). rustc runs inside a process tree the node owns (CF-9): on Windows a Job Object with `KILL_ON_JOB_CLOSE`, on Unix its own process group killed as a group. Windows tracked children start suspended and their primary thread is resumed only after job assignment, including synchronous Git discovery and Cargo routing children; fast exits and helpers cannot race tree ownership. Timeout, cancel and errors end the whole tree, so a linker started by rustc cannot outlive the job and lock sandbox files. If the tree cannot be tracked, the job is refused.
5. Stream stderr line by line to the submitter, rewritten (section 6). When a line is an artifact notification (`{"artifact":"<path>","emit":"metadata"}` etc.), send that file as an `Output` first, then the line, so the submitter writes the file before cargo sees the notification (pipelining).
6. On exit: send every new or changed file in the mapped out-dir (rewriting `.d` files), then `Exit { code }`. Store outputs in the blob store under the submitter's key. Delete the sandbox. The sandbox directory is `jobs/<12 hex>` (CF-29, see section 6); a request whose directory name (that is, owner and job id) is already running on the node is refused and never touches the running job's directory. If the directory cannot be removed at once (locked file), removal is retried by the owned, deduplicated cleanup worker with growing delays (1 s doubling to 30 s, 20 attempts, logged); `jobs/*` is swept the same way when the node starts. See runtime and resource ownership above for queue bounds and shutdown behavior.

Collisions (CF-19): two inputs with different content that would land on the same sandbox file make the executor refuse the job (the submitter runs it locally). The same client path twice with different content is always refused. On a case-insensitive sandbox file system (Windows and macOS are assumed to be; elsewhere `jobs/` is probed once per process, and a failed probe counts as insensitive) names that differ only in case or in Unicode normalization are the same file: case is folded with `to_lowercase`; for normalization no Unicode tables are available (no crate with them is in the tree), so the rule fails closed: a name with a non-ASCII character or combining mark is reduced to its ASCII skeleton (without those characters and without an ASCII letter that a combining mark follows), which makes a composed and a decomposed spelling equal, and names that merely look alike after that reduction (an `é` and an `è` in the same position) are reported as colliding as well, at the price of a refused job in a rare case. Known gap: `;` and the backtick have canonically equivalent non-ASCII characters (U+037E, U+1FEF) that are not reduced. Two inputs with equal content under such names are accepted.

Caps per job, checked before anything is written: at most 100 000 input files, 10 000 directories and 2 GiB of materialized input (declared sizes up front, real sizes again before each write, sharing the submitter's total input limit). `-C linker=<absolute path>` is kept on the peer only when the host triples are equal and a known linker program (`link`, `lld-link`, `rust-lld`, `ld`, `lld`, `cc`, `gcc`, `clang`, `<triple>-gcc`, ...) exists at exactly that path outside the job sandboxes; it is then passed as that native path. Otherwise the flag is dropped and rustc uses its default linker.

Environment accepted by the executor (CF-8, CF-18): the fixed allow-list below, plus the names the job declares in `JobSpec.extra_env` (the submitter's `forward_env`) **that the operator of this node listed in its `accept_env`** (CF-19; empty by default, so a declared name is refused, the job runs on the submitter, and `forward_env` needs a matching `accept_env` on the peers; exact names on Unix, case-insensitive on Windows). `PATH`, `RUSTC_WRAPPER`, `RUSTC_WORKSPACE_WRAPPER`, `RUSTFLAGS`, `LD_*`, `DYLD_*`, `RUSTUP_*`, `MAKEFLAGS`, the tool-affecting names `NODE_OPTIONS`, `NODE_PATH`, `LINK`, `_LINK_`, `CL`, `_CL_`, `INCLUDE`, `LIB`, `LIBPATH`, `LIBRARY_PATH`, `CPATH`, `C_INCLUDE_PATH`, `CPLUS_INCLUDE_PATH`, `COMPILER_PATH`, `GCC_EXEC_PREFIX`, `SDKROOT`, `DEVELOPER_DIR`, `JAVA_TOOL_OPTIONS`, the proxies `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` (any case), `SSL_*`, every `GIT_` name except the build-script data names `GIT_HASH`, `GIT_SHA`, `GIT_SHORT_HASH`, `GIT_COMMIT`, `GIT_COMMIT_HASH`, `GIT_COMMIT_DATE`, `GIT_BRANCH`, `GIT_DESCRIBE`, `GIT_TAG`, `GIT_VERSION` (exact names; new git variables are blocked by default), the C runtime and tool-discovery names `GLIBC_TUNABLES`, `GCONV_PATH`, `LOCPATH`, `NLSPATH`, `MALLOC_*`, `VCINSTALLDIR`, `VSINSTALLDIR`, `VCToolsInstallDir`, `VSCMD_*`, `WindowsSdkDir`, `WindowsSDKVersion`, `UniversalCRTSdkDir`, `__COMPAT_LAYER`, `RUST_TARGET_PATH`, `DEPENDENCIES_OUTPUT`, `SUNPRO_DEPENDENCIES`, `OPENSSL_CONF`, `OPENSSL_MODULES` (CF-27), `SSH_*`, `PYTHON*`, `PERL5*`, `RUBY*` (CF-25; `RUST_LOG` is not on the list: it only makes rustc print more) and machine variables (`SystemRoot`, `HOME`, `TEMP`, ...) are never accepted, even when declared, and a declared name may not override a variable of the peer's own environment; any other undeclared name refuses the job. The never-list also holds `CARGO_HOME` and `CARGO_REGISTR*`. The submitter never sends them either (`forward_env = ["PATH"]` is ignored). `RUSTC_BOOTSTRAP` is accepted because the list below forwards it and it only reaches a job when the submitter itself had it set; the peer's own value never reaches a job.

Environment forwarded from the wrapper (CF-18): an **allow-list**, not a prefix. Cargo sets for rustc (cargo reference, "Environment variables Cargo sets for crates"): `CARGO`, `CARGO_MANIFEST_DIR`, `CARGO_MANIFEST_PATH`, `CARGO_MANIFEST_LINKS`, `CARGO_PKG_{VERSION,VERSION_MAJOR,VERSION_MINOR,VERSION_PATCH,VERSION_PRE,AUTHORS,NAME,DESCRIPTION,HOMEPAGE,REPOSITORY,LICENSE,LICENSE_FILE,RUST_VERSION,README}`, `CARGO_CRATE_NAME`, `CARGO_BIN_NAME`, `CARGO_PRIMARY_PACKAGE`, `CARGO_TARGET_TMPDIR`, `CARGO_RUSTC_CURRENT_DIR`, `CARGO_BIN_EXE_<name>`, `OUT_DIR`; plus `CARGO_CFG_*` (cargo sets these for build scripts only, they hold no user data) and `RUSTC_BOOTSTRAP` (not set by cargo, but a user's value changes what rustc accepts). plus the Apple deployment-target variables `MACOSX_DEPLOYMENT_TARGET`, `IPHONEOS_DEPLOYMENT_TARGET`, `TVOS_DEPLOYMENT_TARGET`, `WATCHOS_DEPLOYMENT_TARGET`, `XROS_DEPLOYMENT_TARGET` (rustc reads them for Apple targets and bakes the value into the objects; a peer's own value is removed from the job environment). `DEP_*`, `TARGET`, `HOST`, `PROFILE`, `NUM_JOBS`, `OPT_LEVEL` and `DEBUG` are variables of build scripts that cargo does not pass to rustc, so they are no longer forwarded. Every other name is forwarded only when the user lists it in the config `forward_env`, and the executor accepts only its fixed list (`guard::design_env`, the same function on both sides, fail closed). Before CF-18 every `CARGO_*` name was forwarded, including `CARGO_REGISTRY_TOKEN` and `CARGO_REGISTRIES_<name>_TOKEN`.

**Build-script environment (CF-21).** A crate whose build script prints `cargo:rustc-env=NAME=VALUE` (or `cargo::rustc-env=NAME=VALUE`; cargo book, "Build Scripts", "Outputs of the Build Script") reads `NAME` with `env!`; cargo puts it into the environment of that package's rustc, where it is not on the allow-list. The wrapper therefore finds the build-script output cargo wrote LOCALLY for this package from `OUT_DIR`: `<build>/<pkg>/<hash>/out` gives `<build>/<pkg>/<hash>/run/stdout` (current cargo layout), `<build>/<pkg>-<hash>/out` gives `<build>/<pkg>-<hash>/output` (older layout); an `OUT_DIR` of any other shape is not guessed at. From the lines of that file it takes **only the names** (the value is whatever cargo set in the wrapper's own environment; nothing read from the file is sent), validates them (`[A-Za-z_][A-Za-z0-9_]*`, at most 128 bytes, not on the never-list, at most 64 names, `guard::build_env_name_ok`, the same function on both sides), keeps those that are set in its environment and forwards exactly those, listing them in `JobSpec.build_env` (protocol 4). The executor accepts a declared `build_env` name without `accept_env` because its source is stamped by the build, **unless the operator set `accept_build_env = false`** (CF-25; default true: the submitter's build script already runs arbitrary code on the submitter, and farm members trust each other fully, SECURITY.md; with false a job that declares any `build_env` is refused and runs on its submitter), still subject to the never-list and to the rule that it may not override a variable of the peer's own environment; the environment of a job may contain nothing beyond the allow-list, `extra_env` and `build_env`. When `OUT_DIR` is set but the output cannot be found or read, the wrapper declares nothing (the remote compile then fails on `env!`, and the failure is judged by a local run, section 10); with `CRABFARM_LOG` set it prints a `stat build_script_output_missing` line. A name that is also listed in `forward_env` is sent as `build_env`.

**Remote failures are explained (CF-29).** When a remote job exits nonzero the submitting node logs, at info level, the crate name, the exit code and the first `error` message of the job (`log_safe`: escaped, cut at 200 characters, nothing else of the output) before the wrapper reruns the crate locally (`RemoteCompileErrorRetry`), so a failure that only happens remotely has a visible cause.

**Env dependencies (CF-18).** A crate may read a variable that is not forwarded (`env!`, `option_env!`). The wrapper reads the `# env-dep:` lines of the planned dep-info output after a remote success (including an explicit `--emit=dep-info=PATH` destination); if a listed variable is set locally but was not forwarded, the result is rejected and the job rerun locally (`RetryLocal`, `LocalReason::EnvDependency`). That `.d` file was written by the PEER, so it is used for nothing but that decision: **a name is never learned from it**. After a local run (any reason) the wrapper deletes the `.d` file beforehand and, when rustc exits 0, reads the `.d` its own rustc wrote; the variables it lists that are set locally and not forwarded are recorded per crate in `<data>/env_forward.toml` (`crate name = [names]`). A recorded name is **never forwarded because of that record**. The record only means "this crate cannot be built on a peer while that variable is set": the next time the wrapper submits the crate with `force_local = true`, the node does not try a peer and answers `RunLocal` at once (the job still enters the dependency graph), so the crate does not bounce between a remote and a local run. A name is sent to peers only when the user lists it in `forward_env`; then it no longer blocks the crate. A crate whose build script re-exports a value with `cargo:rustc-env` needs no `forward_env`: its names travel as `build_env` (see above). `env_forward.toml` holds at most 4096 crates, 64 names per crate and names up to 128 characters (anything beyond is dropped when read and not recorded), is read at most 1 MiB, and is replaced atomically (temporary file, rename) under an exclusive lock on `env_forward.lock`. Variables holding paths (`OUT_DIR`, `CARGO_MANIFEST_DIR`, `CARGO_MANIFEST_PATH`, `CARGO_TARGET_TMPDIR`, `CARGO_RUSTC_CURRENT_DIR`, `CARGO_BIN_EXE_*`) are sent as client paths and mapped on the peer; `CARGO_MAKEFLAGS` is never forwarded. A crate that embeds such a path with `env!` would carry the sandbox path (CF-10): the executor scans every output file (after `.d` rewriting) for the sandbox root as bytes, in the host spelling, the other separator spelling and the `\\?\` prefixed form (UTF-16 is not searched). Debug-symbol `.pdb` files and the `.exp` export files that `link.exe` writes next to a proc-macro DLL are skipped: they list the link's object and output paths by design and nothing loads them (CF-29). On a macOS peer a proc-macro or dylib is linked with `-C link-arg=-Wl,-install_name,@rpath/lib<name><extra>.dylib`, because the default install name would be the sandbox path (rustc loads proc macros by path, not by install name). On a hit it stores nothing of the job, sends `Tainted { path }` instead of that output and stops rustc. The submitter stages every output next to its destination (temporary file); the wrapper applies the staged outputs on authenticated IPC instructions, so a tainted job leaves nothing in the target directory; it discards the staged files and runs the job locally, counted as `local.SandboxPathInOutput`.

**Pipelining (CF-16).** The executor scans each artifact file when its notification arrives, with the same scan, and sends a clean file before the notice line; a tainted one is never sent. The submitter offers the staged `metadata` or `dep-info` to the wrapper, which atomically renames it into place, and relays the notice after acknowledgement (`early_notices` counter, shown by `crabfarm status`). The wrapper can print these two notice kinds once it has checked current dep-info, even when it buffers the diagnostics of a path crate (section 10), so cargo starts dependents of a remote crate while its codegen still runs. All other artifacts (`link`, `obj`, ...) stay staged until `Exit`; from the first such notice on the submitter holds every later frame until `Exit` (files first, then the held lines, then `Exit`), which keeps the order of diagnostics. A notice whose file is not staged, or is not an early kind, is held the same way: cargo never sees a notice before its file exists. A taint found later (for example in the `.rlib`) discards the staged files and the held lines and reruns the job locally; the early `.rmeta` stays and the local run overwrites it. That is safe because a clean `.rmeta` passed the same scan: it holds no sandbox path and is what a local build produces (same inputs, same flags), so dependents that already read it are not affected by the taint. The overwrite is an atomic rename by rustc. A dep-info that lists an env variable which was set locally but not forwarded makes the wrapper stop relaying early notices for that job (its metadata could differ), and the job is rerun locally at `Exit` (section 9, `RetryLocal`); if the dep-info has not been checked before the metadata arrives, the wrapper holds the metadata notice until it can accept the complete result.

**Notices and names (CF-25).** An artifact notification is recognised by parsing the line as a JSON object with string `artifact` and `emit` members, never by looking for the text `"artifact"` in it (a key written with a JSON unicode escape is the same key for cargo). The submitter relays each (file, emit) notice of a job once: a repeat from the peer is dropped, so cargo never releases a crate's dependents twice. Variable names in `forward_env`, `accept_env`, `extra_env` and `build_env` are compared the way the OS compares them: case-insensitively on Windows, exactly on Unix, where `Path` and `PATH` are different variables. The never-list stays case-insensitive everywhere.

## 10. Results and fallback

A successful remote compile or cache replay is recorded only after the submitting
node flushes `Exit` and the wrapper sends `ResultAccepted`. The node verifies and
stages files next to their destinations; only the wrapper renames them into place.
An early `PublishOutput` must receive `OutputPublished` before its notice is sent.
The node keeps final staging files until acknowledgement, retry or disconnect.
The compiler's artifact plan names required outputs, including the real dep-info
path. Before accepting success the wrapper requires current-attempt publication
of all required outputs and readable dep-info that covers its environment inputs.
Invocations without dep-info or with unmodeled output layouts run locally. Early
metadata waits until current dep-info has passed the environment check. A retry
keeps the same pending dependency record until the local result arrives. Failed
delivery, cancellation and unconfirmed results leave no completed record. A
rejected local replay invalidates only the specific entry served.

- Remote exit code 0: the wrapper publishes all required outputs (atomic rename per file), checks dep-info, acknowledges acceptance, prints the buffered diagnostics and exits 0.
- Remote nonzero exit with diagnostics: **never authoritative, for any crate** (CF-21; registry, git, workspace and path crates alike). The wrapper reruns locally with a clean stderr: the remote stderr is buffered, not forwarded, for every crate, and printed only when the remote result is used (this costs at most one duplicate compile on a real error, and makes missing-input and missing-environment problems invisible to the user). Registry crates compile with `--cap-lints allow`, so little is buffered for them. A registry crate that really fails therefore pays one extra local compile, like any other. The wrapper asks for the local run with `RetryLocal`; the node answers `RunLocal` once a local slot is free. The buffering covers diagnostics only: `metadata` and `dep-info` artifact notices may be printed before exit after publication and verified dep-info (CF-16, section 9), so pipelining works for path crates too. When such a job is rerun locally (this case, a taint, an env dependency, an infrastructure failure), the local rerun's stderr is filtered: artifact notices cargo already saw from the remote attempt (same kind and file name) are dropped, because a repeated metadata notice would release dependents twice and cargo does not expect that. The rerun's other notices (the `link` one) and diagnostics pass unchanged. A remote compile error after an early metadata (rare) therefore reruns locally like before; if the local rerun fails too, cargo has a failed unit whose metadata dependents may already have read, as in a native pipelined build.
- **Staged outputs and tainted jobs**: see section 9 (CF-10). `Message::Tainted` and `LocalReason::SandboxPathInOutput` were appended to the protocol.
- **Output caps (CF-19)**: the submitter stages at most 10 000 files and 2 GiB of output per job (counted when each `Output` is announced, early metadata included); the first output over either limit fails the job, the staged files are deleted and the job runs locally.
- **Output paths**: an `Output` must lie under the job's `out_dir` (or be one of the files the invocation announced as products), must be a normalized absolute path of the client's style, and its size and hash must match; otherwise the job is abandoned and runs locally. The node writes each file to an owned temporary name next to its destination. The wrapper performs the rename before printing its artifact notice; early publications are acknowledged before the node releases their staging lease.
- Infrastructure failure at any point (CF-21: no diagnostics are shown before the result is known, so there is no "after stderr began" case): rerun locally; the buffered remote diagnostics are dropped.
- **A wrapper that went local owns its files (CF-25)**: the wrapper closes IPC before starting local rustc if the node did not hand over admission. Since only the wrapper can rename staged outputs into their destinations, a stalled or shutting-down node can never overwrite files from that fallback. Unused staging is discarded.
- **A frozen node costs one wait, not one per rustc call (CF-25)**: after a wrapper's 30 s silence timeout actually expires (never on an immediate connection close/EOF, CF-44), it writes `<data>/node-unresponsive` (its content is the unix second it expires, 3 minutes ahead; written to a temporary file and renamed). While it is live, every wrapper that finds it builds locally at once, without connecting to the node. A running node removes it within 5 s (and at start), so a node that was only briefly stalled is used again immediately; content that is expired, not a number or more than 3 minutes ahead is ignored.
- Every fallback is counted per reason in node stats.

## 11. Wire protocol

- Frame: `u32` little-endian length + postcard-encoded `Message`. Max frame 16 MiB, except protocol-17 Remote Build artifact responses, which may use up to 33 MiB including encoding overhead. Only the authenticated build client accepts these larger responses while receiving results; both Remote Build endpoints must use the same protocol. Blob chunks are `BlobChunk { hash, offset, last, data }` frames.
- Every connection starts with `Hello { proto: u16, node_id, node_name, host_triple, crabfarm_version }` from both sides; a different `proto` closes the connection with `Error`.
- Job connection (P1: one TLS connection per job, rustls session resumption on): `JobRequest` → (`NeedBlobs` ↔ `BlobChunk`*) → `Started` → (`Stderr` | `Output` + `BlobChunk`*)* → `Exit`. Either side may send `Cancel`/`Error`.
- IPC (wrapper to node): `IpcAuth`, then `Submit` (spec, dependency products, planned output destinations, externs, plus the primary input, `-L` dirs and `-l` libraries the node needs to collect inputs). The node answers `RunLocal` (the wrapper runs rustc, then sends `LocalDone`; the connection stays open meanwhile and holds the local slot) or relays `PublishOutput`/`Stderr`/`Stdout`/`Exit` (see section 10 for acknowledgement). While a `Submit` is in flight (input collection, waiting for a peer or for a local slot) the node sends `Keepalive` every 5 s (protocol 3, appended at the end of `Message`), but while a peer runs the job only as long as a frame from that peer arrived in the last 30 s (CF-25), and no longer once it sent `RunLocal` or the final `Exit` (a `RetryLocal` resumes them); a wrapper that receives no frame for 30 s concludes that the node is hung or gone and runs rustc itself, like for a lost connection (CF-19). `Submit.force_local` (protocol 3) tells the node to skip the peers: it answers `RunLocal` once a local slot is free. The wrapper may send `RetryLocal { reason }` after `Exit`, or earlier if relayed diagnostics exceed its budget (section 10). `Shutdown` (CF-22, appended) makes the node shut down cleanly (`crabfarm node --stop`). `LocalDone` carries `capture` (protocol 6): the lines rustc printed, only when the wrapper judged the run cacheable (section 16). Between peers, `CacheQuery`/`CacheHave`/`CacheMiss`/`CacheFetch` (protocol 6) are the first frames of a connection that asks for a cache entry (section 16). `DialBack`/`Dialed` (protocol 7, CF-34) let a peer open a job or cache connection the other way round (section 1). `QueryStatus` is answered with `FarmStatus`, whose counters are `(name, value)` pairs (`remote_ok`, `remote_failed`, `remote_exit_nonzero`, `local.<Reason>`, `bytes_up`, `bytes_down`, `served`, `running_local`, `running_remote`, `local_slots`).
- Message types are defined in `crates/crabfarm-protocol/src/proto.rs`; it is the single source of truth. `src/proto.rs` preserves the root library's compatibility imports.

## 12. Configuration (`config.toml`)

Management editors serialize config changes per data directory. The same capacity and cache limits apply to file loading, live reload and management edits. Management confirms mode, capacity and cache changes against the active status reply before reporting them as applied.

```toml
node_name = "desktop"          # default: hostname
listen = "0.0.0.0:47070"
slots = 32                      # default: half the logical CPUs, minimum 1
accept_remote_jobs = true
peers = []                      # static peer addresses
auto_install = true
max_auto_toolchains = 4         # toolchains this node installs by itself for peers
remote_incremental = "local"    # "local" | "strip"
proc_macro_policy = "sandbox"   # "sandbox" | "strict"; live-editable in UI Settings > Builds
local_only = []                 # path prefixes never sent to peers
sensitive = []                  # path prefixes: no blob retention on peers
retain_blobs = true
cache_max_gb = 20
cache = true                    # compile cache, local and farm-wide (section 16)
cache_worktrees = true          # stable compiler paths and registry sharing
cache_entries_max_gb = 10       # size limit of the compile cache's own store
job_timeout_min = 30
forward_env = []
accept_env = []                 # names this node accepts as extra job variables from submitters (their forward_env)
accept_build_env = true         # accept names a submitter's build script declared (rustc-env); false: such jobs run on their submitter
local_slots = 16                # concurrent local rustc runs; default: half the logical CPUs, minimum 1
mdns = true                     # tests and fixed setups set false
prefer_remote = false           # true: eligible jobs go to a peer with a free slot even if local slots are free
# build_mode = "automatic"      # optional: automatic | prefer_remote | prefer_local | adaptive; overrides prefer_remote
adaptive_cpu_percent = 85       # Adaptive: admit only below this machine-wide CPU %
adaptive_memory_reserve_mb = 1024 # Adaptive: reserve this or 10% of RAM, whichever is greater
adaptive_job_memory_mb = 1024    # Adaptive: estimated RAM budget per local compiler
```

The submitting operator can approve additional files per package. Add tables
at the end of the node's `config.toml` and restart that node:

```toml
[[extra_inputs]]
package = "/work/project/reader"
files = ["/work/project/generated/data.txt"]
```

Use canonical absolute local paths (on Windows, for example,
`C:/work/project/generated/data.txt`). The package matches exactly; it does not
apply to its dependencies. Up to 64 packages with up to 64 files each are
supported. There is no directory or glob expansion, and no declaration is read
from project files or the network. Only approve files that may be sent to farm
peers. For generated files, finish generation before rustc starts and use paths
that remain valid in the mapped layout, such as a relative `include_str!`.
An embedded machine-specific path still causes fallback; source and binary
contents are never patched to make them portable. The normal peer transfer,
retention and size policies apply. Existing cache rules still require dep-info
coverage; extra declarations do not add Cargo freshness tracking for files
that rustc or the build script did not report.

## 13. Observability

Management can sample authenticated status and activity over one connection. Node ownership and readiness are separate observations; launch does not prove readiness. Settings confirmation decodes typed active values from the existing status encoding and does not substitute saved values for missing active ones. Watch and build reports use the reported node instance to detect restarts (watch falls back to counter resets with older nodes). A missing counter does not prove zero. Operational logs record a remote compiler exit code without its diagnostics. Diagnostic payloads remain available to the wrapper and are omitted from debug formatting.

- `crabfarm status`: table of peers (name, OS/host, slots busy/total, speed, RTT, bandwidth), local running jobs (crate, where, elapsed), counters (remote ok, local by reason, bytes up/down) and the compile cache line (section 16). `crabfarm status --watch` (`-w`, optional `--interval`/`-n` in `0.1..=3600` seconds, default `1`) reuses one authenticated IPC connection (reconnecting automatically if the node stops or restarts) and renders a live view with ASCII slot bars for this node and each peer, session counter deltas `(+N)` since watch started (reset if the node restarts), and instantaneous upload/download rates. On a TTY it uses alternate-screen ANSI updates (enabling Windows VT processing via `SetConsoleMode` and restoring it on exit; respecting `NO_COLOR`) and prints the final snapshot to scrollback on Ctrl+C; on non-TTY stdout it emits plain newline-separated snapshots and exits cleanly on `BrokenPipe`.
- Logs: `tracing` to stderr and appended to `<data>/logs/node.log` (**rotation is P2**), level from `CRABFARM_LOG` (default `info`; the wrapper prints its local-classification reasons to stderr when `CRABFARM_LOG` is set). Info level logs crate names, sizes, timings, failed job-connection causes, `TooLarge`, embedded local paths in `OUT_DIR`, and the full artifact paths of the first 64 distinct `UnknownDependency` failures per node run — never stderr contents, environment values, keys or tokens (CF-45).
- `status` also shows peers that are known but offline, and a one-line summary first. While the `node-unresponsive` marker (section 10, CF-25) is live it starts with a warning line saying how long wrappers still skip the node, also when the node does not answer the status query. The counter `wrapper_gone` counts remote jobs dropped because their wrapper had left. `crabfarm doctor` walks the resolved Cargo target directory (or a supplied profile directory) without requiring profile names or layout markers. It collects regular `lib*.rlib` and nonempty `lib*.rmeta` files directly from every visited directory, covering host, cross-target and custom profiles, examples, `deps/`, and unit outputs such as `build/<crate>/<unit-hash>/out`, including nested output directories. Normalized absolute paths are counted once. The walk skips symlinks (including a symlink root), prunes directories named `incremental` and build-script output trees shaped as `build/<crate-hash>/out`, and visits at most eight directory levels below the root and 100,000 directory entries in total. Deeper or excess entries are omitted, so counts describe only the visited portion when either limit is reached. Discovery uses names, file types and metadata rather than reading arbitrary file contents; each candidate is compared with the dependency graph using its existing stamp/hash validation to distinguish recorded, changed and unrecorded libraries. Empty `.rmeta` placeholders from `clippy --all-targets` `--test` targets are ignored (CF-44). Doctor notes online peers with `accept_remote_jobs = false`, and prints a `CRABFARM_LOG=debug` + `node.log` note whenever it reports a warning or problem (CF-45). `crabfarm doctor --dump` (optional `--out <PATH>` and `--log-lines <N>`, default 200, conflicts with `--fix`) emits a strictly read-only, secret-free diagnostic bundle covering findings, effective `config.toml`, cargo/wrapper env & global/project configs, local and peer toolchains/targets with compatibility checks, all counters, on-disk metadata (never reading keys, `ipc.token`, or `invites.toml`), and the last `N` lines (capped at 256 KiB from EOF) of `logs/node.log` (CF-47).

**Actionable local decisions.** Management supplies the same guidance for
`crabfarm status`, status watch, build reports and UI Activity. Positive
`local.*` counters are ranked by count (name breaks ties), with an explanation
and a next step. Intentional compiler/output restrictions and placement choices
are distinguished from blocked delegation and local retries. Guidance covers
incremental profile settings and the explicit incremental-strip option (including
lost reuse), toolchain/target checks, unrecorded or changed dependency artifacts,
generated/native input coverage, and explicit non-secret environment declarations
and forwarding. It explains operator-approved extra inputs and never
suggests weakening authentication, input validation or the strict macro safeguard.
`NoPeer` remains an aggregate compatibility/availability reason, not a diagnosis
of a particular missing compiler or target. Unknown future reasons stay visible
as unclassified, with control characters removed and names limited to 64 characters.
The Activity page presents ranked decisions in a table with count, category,
explanation and next step, and labels the counts as since the node restart.

When `proc_macro_strict_local` is observed alongside `local.NotEligible`, at most
that many decisions are split out as intentional `StrictProcMacro` work; their
count is subtracted from the generic category, so totals do not grow. Neither
absent counters nor a strict-policy setting alone manufacture historical jobs.
The activity table labels the intent of recorded reasons where known; a per-job
`NotEligible` keeps its raw label because the wire reason is aggregate.
Status and UI counts cover this node since restart; build-report guidance uses
before/after deltas and is withheld when the node interval is unavailable or
changes. These are observed decisions, not complete job history: wrappers that
bypass the node are invisible, and build scripts run outside the rustc boundary.

**Build timing report.** Reports are enabled by default for build-capable `crabfarm cargo`
invocations (also through `cargo crabfarm` or the enabled Cargo dispatcher).
Help/version and non-build commands do not produce a report. Set the process-local
`CRABFARM_BUILD_REPORT=0` to suppress both printing and saving.
The command prints Cargo subprocess wall time and the submitting node's counter
deltas on stderr. Unavailable before/after snapshots or a changed node instance
are reported without stage totals. The report does not change Cargo arguments, placement rules, cache rules or exit
status. In report mode, wrappers wait for the node to close the connection after
accepting a remote or replayed result, so the final snapshot can include it.
Aggregate text and a creation timestamp are saved privately in
`<home>/build-reports/history.json`; no project paths, arguments, diagnostics or
environment values are stored. On each save, reports at least seven days old are
removed and the oldest records are evicted to keep at most 1,000 reports and
1 MiB of serialized history. Reads are bounded to 1 MiB plus one byte; damaged or
oversized history is replaced. Each report is limited to 16 KiB. Concurrent CLI
writers use an OS file lock with a one-second deadline and an atomic private
replacement; a crash can leave at most one temporary history file (another
1 MiB), which the next save replaces. Cleanup happens on writes, so expired
history can remain while idle, still bounded by the size cap. Persistence errors
are reported without changing Cargo's exit status.
Compare builds with the same report setting. Counts are node-wide within the build
interval: other builds may contribute, and wrapper bypasses are invisible.

The node records totals and sample counts over a fixed set of stages: input
preparation (including its queue), cache lookup/checking and replay, local
admission and compiler or retry, and remote connection, reservation, upload,
sandbox preparation, compiler and output transfer. Output receipt measures each
announced blob through local staging, so it can overlap compiler time for early
metadata. Compiler time on the executor is from spawn through observing child
exit after draining diagnostics; streaming and backpressure can affect it. Cache replay can include local or
farm entries and is reported separately from compiler runs. Local compiler time
spans `RunLocal` to `LocalDone` and includes the configured inner wrapper.
Remote stages are grouped by whether the wrapper accepted a successful result;
failed, rejected and abandoned attempts do not enter the accepted group. Aborted
stages may have no sample. Each stage sample is capped at 24 hours; a peer can
report one numeric sample per supported executor stage after `Started`, bounded
by the observed job interval. Protocol 11 appends `Timing` on the authenticated
job connection; existing messages and cache formats keep their encodings. The
report also shows measured wall time, existing cache/input reuse counters and
ranked local decisions. Stage totals can overlap and are not estimates of time
saved. Timings do not carry crate contents, paths, environment or credentials.

## 14. Testing

- Unit tests: arg parsing/classification, argfile expansion, path mapping round trips, stderr and dep-info rewriting, framing, join-code encode/decode, blob encryption.
- Integration test (`tests/e2e_two_nodes.rs`, light, offline): two nodes as child processes of the built binary on `127.0.0.1` ports (mDNS off, separate `CRABFARM_HOME`s; farm create, invite, join), then `crabfarm cargo build --release` of `tests/fixture` (`app` bin, `core_lib` with a warning, `derive_mac` proc macro, `util` with a build script and a warning inside `OUT_DIR`; no registry crates; copied to a temp dir). Node one has `local_slots = 1` and `prefer_remote = true`. It checks that the binary prints the expected text, that at least three jobs ran remotely, that warnings show client paths and no sandbox paths, that a second build recompiles nothing (dep-info), and that a compile error is reported with client paths, a nonzero exit and a local rerun. Note: cargo 1.100's build layout puts each unit's intermediate files in `target/<profile>/build/<crate>/<hash>/out`, so the `--out-dir` is that directory, not `deps/`. rustc also applies the `--remap-path-prefix` flags the executor adds to its own diagnostics, so the executor's stderr rewriting is a second layer: the test fails when `.d` rewriting is off, and when stderr rewriting and the remap flags are both off.
- `tests/cf28_cache.rs` (CF-28, light, loopback): a two-node build, `cargo clean`, the same build again (every eligible crate is a local hit, the outputs are byte-identical, the app runs, warnings are replayed, nothing went to the peer); a second node with another data directory gets the first node's results as farm hits and keeps them; a `sensitive` path is never cached; a damaged cache blob means a normal run and the cache heals; a crate that reads an unforwarded variable never gets a stale hit in either direction; `cache stats|clear`; a crate whose proc macro reads a file outside the package is never served stale (the file changes between builds, on one node and on a farm where the crate fails on the peer); a crate that first uses a constant macro on a peer and then, with the macro crate unchanged, a macro that reads an outside file, built locally while the peer is gone, shows the outside file every time (R1); a crate without a proc macro in its closure is cached when it builds locally while one with a proc macro is not; a sensitive job leaves no file at all in the cache store (R3); a rejected hit deletes its entry (R6); a wrapper of another IPC protocol version is refused with an error. The clean/cache/fresh rebuild test also checks default timing reports, saved history, process opt-out and persistence failure without changing build success; strict-policy tests switch policy through live authenticated reload with caching on and off. The rebuild test can also run an optional fixed local/remote baseline (see [timing baseline](DISTRIBUTED-COMPILATION-NOTES.md#timing-baseline)). Unit tests in `ccache` show that every component of the key matters (and the order of inputs and variables does not), the dep-info coverage rule, entry round trips, tampering and the size cap on files read for an entry; `toolchain` (built-in target names), `ipc` (version frames) and `node` (cache questions leave no waiter) have their own.
- No load tests, no CPU-burning benchmarks on the owner PC.

## 15. Phase plan

- **P1** (this round): everything above unless marked P2/P3; Windows to Windows tested on the owner PC with two local nodes; real notebook + desktop run by the owner.
- **P2**: cross-OS jobs without proc macros (`--target` added, needs_host routing), ~~result cache keyed by (toolchain, normalized args, env, input hashes)~~ (done in 1.0.0, CF-28, section 16), ~~`crabfarm status --watch` live view~~ (done, CF-46), `node --detach` and autostart helpers (opt-in commands only), revocation list, persistent job connections.
- **P3**: proc-macro rebuild for the executing peer's host: peers record the job specs of proc-macro crates and their host dependency chain and replay them with `--target <peer host>`; result cached per host.

The first mixed-OS setup to validate is an x86-64 Windows MSVC build
using a macOS worker. The Mac uses a native Rust toolchain of the same release
and commit with `x86_64-pc-windows-msvc` installed. Final linking, build scripts
and jobs with a proc macro anywhere in their dependency closure stay on the
Windows host (or use an eligible same-host peer). Jobs that use stable compiler
paths still require a matching host; set `cache_worktrees = false` on the
Windows submitter to try those registry crates with the exact-path policy.
The executor smoke test gives the Apple Silicon and Intel macOS runners a
Windows client's `src\lib.rs`, compiles for x86-64 MSVC and verifies library
artifacts, `file!()` paths in the root and a child module, and dep-info. The
Windows runner performs the reverse executor test for Apple Silicon output.
A separate native macOS companion job runs Clippy and UI unit tests, then builds
the UI beside the CLI and daemon.
These checks complement the per-host authenticated loopback tests; the
full workflow also needs a build, local link/run and Cargo freshness check
on a real Windows/macOS farm. The [2026-12-07 field trial](FIELD-NOTES-MACOS.md)
passed a directed authenticated metadata compile in 587 ms; the full live
library/link/freshness check remained incomplete.

A macOS submitter can also request Windows-target Rust libraries or metadata.
Final Windows executable/DLL linking in that workflow stays on the Mac and needs
a locally runnable MSVC-compatible linker plus the target CRT/SDK; installing the
rustup target alone is insufficient. The controlled executable profile in section
5 requires matching Windows hosts and does not apply to this mixed-OS link.
Build scripts and test execution also stay on the submitter. The
[macOS node guide](MACOS.md) documents cargo-xwin setup (including Homebrew's
separate `lld` formula), checks that need no final Windows link, and Windows
execution/installer limits. This setup guidance does not extend the live-trial
acceptance claims above. Existing target/argument cache keys and conservative
mixed-host eligibility/fallback rules continue to apply.

On macOS, Doctor (also used by the companion's setup checks and diagnostic dump)
reports worker compiler/target compatibility separately from optional Windows
cross-link tools. It compares native compiler release/commit and the target on
that same advertised installation with online Windows x64 peers; unavailable
node/peer status leaves compatibility unknown. It discovers executable
`clang-cl`, `lld-link`, `llvm-rc` and `cargo-xwin` files on the process PATH without
running them. Missing optional tools or Windows worker prerequisites are notes,
with manual commands and a guide link; they never become automatic repairs.
Discovery does not attest tool versions, SDK contents or a successful build.
No Homebrew invocation, rustup install, SDK download or shell-profile edit occurs
as part of these checks. PATH differences between the companion and terminal
are reported as a limitation.

## 16. Compile cache (CF-28)

A built-in cache of rustc results, on this machine and across the farm. It is part of 1.0.0 and on by default (`cache = true`). The idea is sccache's, the place is different: the node already sees every eligible rustc invocation, already hashes all its inputs and already moves results around, so the cache sits there and works for local runs, remote runs and the farm alike, with the same eligibility rules and no extra process.

**What is cacheable.** Exactly the remote-eligible invocations (section 5), including metadata-only binaries/tests: no incremental, not under a `local_only` prefix and not under a `sensitive` prefix, and not a job whose crate the wrapper knows reads an unforwarded variable (`force_local`, section 9). With `retain_blobs = false` nothing is cached on this node either (such a node asked to keep nothing). Jobs with `no_retain` (such as sensitive sources or invocations stripped of incremental flags) are never stored or served, by the submitter or by any executor. Executable linking, test execution, build scripts and `clippy-driver` run locally as before.

**Key.** BLAKE3 (`derive_key` context `crabfarm compile cache key`) over a canonical encoding in which every field is tagged and length-prefixed (so no two field lists give the same bytes) of:

1. the cache format version and the crabfarm major version (a new format or major simply never finds old entries);
2. the compiler: release, commit hash and host of the submitter's `rustc -vV`; and the target. Only a built-in target is cached: its name appears in `rustc --print target-list` of the job's own toolchain (asked once per toolchain). A target specification file (`.json` or a path) or any custom name is never cached: its content is not an input the key sees;
3. the working directory (relative paths in the arguments are taken from it);
4. the full argument list as the wrapper sends it to a peer: after argfile expansion, every path a CLIENT path exactly as cargo passed it (nothing sandbox-specific: the remap flags and sandbox mapping are added later and are not in the key), `--target` as added by the wrapper;
5. the forwarded environment, names and values sorted by name: cargo's allow-list, `forward_env`, and the `build_env` names of the crate's build script (so `rustc-env` values are in the key), and the Apple deployment-target variables when set (`MACOSX_DEPLOYMENT_TARGET`, `IPHONEOS_DEPLOYMENT_TARGET`, `TVOS_`, `WATCHOS_`, `XROS_`: rustc bakes the minimum OS version into the objects of an Apple target, so they are forwarded like the cargo variables, are in the key, and a peer's own value never reaches a job);
6. every input, sorted by path, as (path, BLAKE3, executable bit): the primary input and every file of the package directory as collected for a job (section 8), the `OUT_DIR` files, the whole `--extern` closure (so a changed dependency changes the key of every dependent) and native libraries.

The path-policy marker and logical root roles are also part of the key (see worktree sharing below). The job id, `no_retain`, `needs_host`, `dirs` and the machine that did the work are not part of it.

*Why this is complete for rustc.* rustc's output files and printed lines are a function of the compiler, its arguments, the environment variables it reads, the files it reads and its working directory. 1 to 4 and the working directory are in the key. For the environment, the key holds the variables that travel with a job; a variable rustc reads that does not travel (`env!`/`option_env!` of a name outside the list) is caught by the dep-info instead, which lists every variable the crate read: a hit whose dep-info lists a variable that is set on the submitter and was not forwarded is rejected by the wrapper exactly like a remote result with that property (section 9, "Env dependencies"; the wrapper re-runs the crate locally), and a local result whose dep-info lists such a variable is never stored. For files, the key holds the inputs the job sends; a file rustc reads from anywhere else (`include_str!("../../shared.txt")`, a primary input outside the package directory) is not in the key, so an entry is stored only if its dep-info names at least one file and every file it names is one of the hashed inputs (`ccache::deps_covered`). That closes the gap the remote path already has (such a crate fails on a peer and is built locally): the crate is built locally and not cached.

*Known gaps.* (1) The compiler is identified by release, commit hash and host, not by the content of its installed files: a modified toolchain with the same commit hash counts as the same compiler. (2) The `.pdb` of a proc-macro DLL on Windows is not part of an entry (nothing reads it). (3) A rustc whose output is not deterministic gives whichever result was stored first. (5) A proc macro that reads an outside file only when it exists, see "Proc macros". (4) Same path: the key holds the client paths exactly as cargo passed them (working directory, `--out-dir`, `-L`, `--extern`, `CARGO_MANIFEST_DIR`), because rustc writes them into its output and diagnostics. With the exact-path policy an entry is therefore reused only by a build at the same paths, on this machine or on another farm member; a different checkout path is a miss, never a wrong hit. The reverse is not covered: two machines that use the same path with different files outside what a job ships (a header or data file that a crate reads through a path no input names) are not told apart by the key; such a read shows in the dep-info and `deps_covered` refuses to store it, and a proc macro is handled by the rule below.

### Broader sharing investigation (Batch 5)

This slice adds evidence, not new cache eligibility, key normalization, protocol
messages or trust guarantees. The existing narrow Windows policy below remains
unchanged. Reproduce its bounded two-node, throwaway-farm probe with
`cargo test -p crabfarm --locked --test cf28_cache stable_registry_results_cross_worktrees_and_restore_current_paths -- --exact --nocapture`.
After the existing shared/local/farm replay and source-edit checks, the probe
copies identical package bytes into a different registry home. Both caches must
miss, one new remote compilation must succeed, and its `.rlib` and `.rmeta` must
match an independent node-absent local compile at that new source location.
The test is Windows x64 MSVC-only; skipping it elsewhere is not validation.
The storage unit probe `broader_sharing_probe_retains_registry_and_execution_identity`
checks that registry argument/input/environment paths, release/commit/host,
target, debug flags, profile, generated content, environment, logical roles and
policy marker remain exact. The probe asserts compiler-host sensitivity; removal
of compiler-host hashing from the implementation was not mutation-tested.

Inspection establishes these blockers to a broader safe rollout:

- Linux/macOS still need independent local/remote/replay compiler-equivalence
  evidence including source/debug paths, diagnostics, dep-info, downstream
  linking, Cargo freshness and edits. This Windows run cannot supply it.
- Different registry homes and workspace sources need an explicit versioned
  source-role policy applied identically offline, locally, remotely and on retry.
  Erasing source paths only in the key would conflate `file!()`, embedded debug
  paths and path-valued environment. Current sources remain exact; binary
  patching is not a solution.
- Compiler identity is release/commit/host, not a digest of installed rustc,
  sysroot libraries or backend contents. Modified installations with the same
  reported identity are an existing gap, not a complete-content identity proof.
  Link profiles do not repair it: profile jobs are excluded from result caching.
- Generated/native inputs and proc macros require separately proven read,
  environment, tool and output closure. Optional proc-macro outside reads remain
  a known sandbox-policy gap; strict policy bypasses reuse. Executable linking,
  native/debug companion exclusions and custom-target restrictions stay intact.
- TLS authenticates farm membership, not compiler equivalence or honest output.
  Cache entry/blob AEAD and BLAKE3 detect corruption, not a malicious authorized
  producer; farm members retain full mutual trust. No cross-farm import is added.

Existing lookup/store and invalidation remain the baseline: local then farm
lookup; exact before shared keys; accepted results only; bounded full-blob
authentication before serving; wrapper output/environment checks; corruption
falls back and forgets only the inspected entry; independent blob/index size and
unused-age eviction. Eviction is not a distributed revocation mechanism: clearing
one node does not invalidate a peer's entry. A future policy/identity change must
version its key space (and bump the wire version for incompatible messages),
rather than rely on age eviction to remove old semantic results. No protocol or
cache-format bump is needed for this investigation-only slice.

**Worktree sharing.** `cache_worktrees = true` is the default. Set it to `false` or turn it off in Settings > Cache to use exact paths. The policy declares stable compiler-visible working, output and dependency paths for eligible registry library invocations. It can change debug/source-path representation inside artifacts; physical I/O directories remain independent. It applies at the next rustc invocation, even with compile caching disabled or no node running. Cargo-fresh artifacts do not invoke the wrapper; rebuild them to apply the policy. No configuration is changed automatically.

The first policy admits absolute primary sources under a package path containing `registry/src`, no `OUT_DIR` or primary-workspace marker, only dependency search directories, no native links, no user remaps or incremental flags, and unambiguous directory roots outside the registry package. Direct `.rmeta`/`.rlib` extern files receive explicit file roles (which may sit under a dependency directory role); their filenames, Cargo identity hashes, extensions and content hashes remain exact. This covers Cargo moving byte-identical metadata from a pipelined unit output to its completed `deps` copy without treating different artifacts as equivalent. Longest-prefix mapping gives file roles precedence. Duplicate extern bindings and other overlapping roots are refused. Registry sources stay at the same absolute location in the key: moving registry homes is still a miss. Initial rollout is limited to the validated Windows x86-64 MSVC host; Unix mapping is unit-tested but remains disabled until its independent compiler-equivalence tests run. Rustc must be from the supported 1.100+ generation and remote execution must use the submitter's host. Proc-macro compilation is excluded. The node additionally excludes a proc macro anywhere in the dependency closure, extra/build environment declarations, and non-host targets from shared-result caching. Unsupported jobs retain exact-path behavior; path-policy invocations whose closure excludes sharing retain their declared compiler remaps but only exact entries.

Physical roots map deterministically to `C:\__crabfarm_v1\cwd|out|depsN` on Windows or `/__crabfarm_v1/cwd|out|depsN` on Unix. A cwd already equal to the registry package needs no cwd mapping. Roots are component-bounded, ordered roles; overlapping/ambiguous layouts are declined. Normalized keys translate only structured path roles, cwd, path-valued environment and input locations. Plain strings, flags, Cargo metadata/extra-filename values, compiler/target identity and content hashes remain exact. The policy marker and ordered logical roles are part of both keys. Shared keys do not erase arbitrary path-looking text.

The wrapper applies the identical remaps and normalized argument spellings for local, remote and fallback execution, including a node-absent compile. An in-flight local retry keeps the submission policy snapshot. Local execution also applies an identity remap of the source root to match the remote compiler’s remapped-source metadata flag, even when the final source spelling is identical. Rustc uses all remap scopes: omitting diagnostics scope leaves unremapped paths in `.rmeta`. The executor first maps its sandbox to client paths, then overrides the declared roles with stable paths. Diagnostics, artifact notices and dep-info are rendered back for the current client; binary artifacts are never patched. Local captured diagnostics/dep-info use the same reverse rendering. User remap combinations are initially outside this policy.

Lookups try exact-path entries first, then shared entries, counting a job miss once. Accepted remote results populate both indices where eligible; ordinary local results populate only the exact index initially. Entries use cache format 4, which invalidates earlier indices without deleting them because their producers did not all enforce the current artifact and environment acceptance rules. Each entry carries the producer's physical/logical bindings. After authentication and blob validation, replay maps declared output paths through their role into the requester's paths and rewrites only dep-info and diagnostic text, recomputing transformed dep-info hash/size. Output bounds, wrapper environment checks and atomic staging continue to apply. A shared entry is refused when dep-info records a read of a path-valued variable whose physical value varies under the policy. Invalid bindings, corrupt blobs or rejected outputs cause normal fallback. `cache_shared_eligible`, bounded `cache_shared_skipped.*` reasons and `cache_hit_shared` supplement the ordinary cache counters; no historical miss reason is inferred from a missing entry.

The end-to-end regression uses two distinct working/output directories and one registry source location, compares remote/replayed `.rlib` and `.rmeta` against an independent node-absent local compile (including debug info and `file!()`), links/runs a consumer, exercises local and farm replay, restores deleted outputs and checks source-change invalidation. A separate Cargo regression builds a three-library dependency chain in two worktrees and a node-absent local worktree, checks all library artifact bytes match, runs each consumer, and checks Cargo freshness. Retention has a separate cache-disabled regression covering cold/warm inputs and failed compiles.

**Strict proc-macro input policy.** Select **Strict** under UI **Settings > Builds > Proc-macro inputs**, or set `proc_macro_policy = "strict"` in the submitting node's `config.toml` and reload settings, to keep every submitted crate with a proc macro anywhere in its dependency closure local. The UI saves the choice and confirms the active policy through authenticated IPC. A stopped node uses the saved value on its next start; a failed confirmation reports saved-but-not-applied. Each submission snapshots its policy, so already submitted jobs retain their decision through preparation and queue waits. During job preparation the node checks its recorded dependency graph before input hashing, local/farm result lookup or remote dispatch, including when the result cache is disabled. An unknown, missing or changed dependency prevents delegation and reuse; a fallback attributed to it is counted as `UnknownDependency`. A local run due to the strict policy is counted as `NotEligible` plus `proc_macro_strict_local`. Local invocations still enter the dependency graph. These jobs have no cache context: existing entries are bypassed and local results are never stored. Compiling a proc-macro crate itself remains eligible when its dependency closure contains no proc macro.

`crabfarm status`, `crabfarm status --watch` and the UI's input/result reuse page explain the active strict policy and number of proc-macro dependency jobs kept local since restart. These intentional local decisions are not failed remote attempts and cover only jobs submitted to the node; wrapper bypasses are not a complete history. Strict reduces delegation and result reuse until macro inputs can be verified. The default `"sandbox"` retains the optional-file gap described below. Strict does not enforce macro file access or change third-party inner-cache behavior, Cargo freshness, build-script execution or the farm trust model. Rebuild after changing an untracked input: Cargo cannot detect that edit itself.

**Proc macros (sandbox policy).** rustc reads, while it compiles, exactly: the compiler and its arguments, the working directory, the files named in the dep-info (`include_*!`, `mod` files, `tracked_path`), the environment variables it reports there (`env!`, `option_env!`), the `--extern` libraries and what they re-export, and the files in the package directory that cargo's build script produced (`OUT_DIR`, hashed) or announced (`rustc-env`, in the key). Build scripts are run by cargo, not by rustc. Everything in that list is in the key or checked before storing (`deps_covered`, the wrapper's env-dep check). A **proc macro** is the exception: it is native code that runs inside rustc and can read any file or run any program (sqlx's offline data in the workspace root, say), none of which the dep-info or the key sees. The rule is therefore by where the result came from, and nothing is remembered about a crate between runs:

1. A result of a **remote** run (accepted by the wrapper) is stored, whatever the crate uses: the peer's sandbox held only the shipped inputs, so whatever the crate read is in the key, by construction. The executing peer stores only the remote jobs it ran. A submitter that fetched an entry from the farm may keep it (its producer was a remote run).
2. A result of a **local** run of a crate with NO proc macro in its `--extern` closure is stored, for the reasons above (the key plus `deps_covered` cover everything rustc reads). A local run whose dep-info lists a variable that is set here and not forwarded is never stored (wrapper), and neither is one that ran because a remote attempt failed with a compile error or was rejected (`RemoteCompileErrorRetry`, `EnvDependency`): such a crate depends on something the job did not carry.
3. A result of a **local** run of a crate WITH a proc macro in its closure is **never stored**. There is no proof, no per-crate memory and no revocation: an earlier remote success of the crate says nothing about a later local run (the user may have switched to a macro of the same macro crate that reads an outside file, which the key cannot see), so the rule looks only at this run.

*What this guarantees, and what it does not.* An entry of a crate that uses a proc macro was produced in a sandbox that held only the shipped files; an entry of a crate without one was produced by a compiler that read only what the key and the dep-info cover. A macro that needs an outside file fails on the peer, its crate then runs locally and is not stored, so it is never served stale. A macro that reads an outside file only if it exists (and otherwise falls back) succeeds on a peer without it: that remote result is stored under a key that does not contain the file, so a later hit ignores changes of that file. The farm cannot see this: it is a known gap (5). A macro that reads a file that is in the shipped inputs is covered by the key.

The cost is deliberate: a node without any peer, or a crate that always runs locally and uses a proc macro, has no result cached for it; correctness comes before hits. `crabfarm cache stats` and `crabfarm status` show how many local results were not cached (`N local results not cached: they may depend on more than the key covers`; counter `cache_local_skipped`). That count also holds the reruns after a remote failure.

**Value.** The output files (path below the client `--out-dir`, BLAKE3, size; the files themselves in the cache's blob store), the printed lines in order (stdout and stderr, diagnostics and artifact notices, as text) and nothing else: only runs that exited 0 are stored, a failed compile never is. Warnings are cached and replayed like sccache does. For a local run the files are those named `<crate><extra-filename>.*` or `lib<crate><extra-filename>.*` in the out-dir that were written during this run (modification time not older than the start of the run, with 2 s of slack; cargo's hash in `extra-filename` is unique per unit; without it the set cannot be told apart and the run is not stored), except `.pdb`, `.dll.lib` and `.exp` files, which nothing reads from an entry; for a remote run exactly the files the peer sent. An entry with more than 64 files, a file over 256 MiB (the most a replay reassembles), 512 MiB in all or 8 MiB of printed text is not stored: what could never be replayed is not kept.

**Storing.** On the submitting node, after a job ended well: a local run (the wrapper tees rustc's output while passing it through and sends it with `LocalDone`; the node reads the output files, checks that every input still has the hash in the key, because the user may have saved a file while rustc ran, and writes the entry); a remote run (the node keeps the blobs as they arrive and writes the entry only when the wrapper has accepted the result, that is, when it sends `ResultAccepted` after `Exit`); a result fetched from the farm. The executing peer stores the entries of the jobs it executed, computing the same key from the `JobRequest` (a job that was tainted, cancelled or failed stores nothing). A local run, including a rerun after a remote attempt (a tainted result, an infrastructure failure), is stored when no proc macro is in its closure (see "Proc macros"); a stored rerun keeps the artifact notices cargo had already seen from the peer in its capture though they are not printed twice. A rerun that exists because of a remote compile error or a rejected result is never stored. The node reads an output file for an entry only after its size is checked against the entry limits (a local run can leave any size), and a remote job records output blobs only when the job may enter the cache at all: a `sensitive` or `local_only` job leaves nothing in the store. Deleting an entry that failed verification never deletes a newer one that a concurrent store has written in its place. The inputs are hashed (the same work a remote job needs) only for jobs the cache can use: a job with a target given as a file, a job under `local_only`/`sensitive`, a target that is not built in, or any job on a node with the cache off is prepared by the scheduler only when a peer looks better than a free local slot.

**Hit.** Before anything else the node collects and hashes the inputs (the same work the scheduler needs for a remote job; file hashes are cached by path, size and mtime), builds the key and looks it up, first in its own cache, then in the farm. A hit is replayed through the same code that applies the result of a remote job: every output is checked against the size and BLAKE3 of the entry, staged by the node next to its destination and renamed into place by the wrapper (a temporary file and an atomic rename, so the files have the current modification time, as if rustc had just written them), the printed lines are relayed in order with the artifact notices (a `metadata` notice goes out once its file is in place and dep-info is verified, so pipelining works) and `Exit { 0 }` follows. Because the wrapper judges a hit like a remote result, it also reads the restored `.d` and rejects the hit when it lists an unforwarded variable that is set (above); the node then deletes this node's entry (counter `cache_rejected_removed`), so the same hit is not offered and rejected again. Cargo sees what a real run produces; its fingerprints use the `.d`, which holds client paths, so the crate is fresh.

**Farm lookup.** Only on a local miss. The submitter sends `CacheQuery { key }` over the already authenticated control connection of each online peer (at most 8, chosen by node id; all at once; no new connection per question, so questions cannot take the unauthenticated accept slots that job connections need; at most 2 questions in flight to one peer, further ones wait for a place; at most 16 lookups in flight per node, beyond that the job is a miss). The peer answers `CacheHave { key, bytes }` or `CacheMiss { key }` (answers are matched by key; a question that times out, cannot be sent or whose asker is gone leaves no waiter behind; a peer answers at most 16 questions at once and with `CacheMiss` when its cache is off or `retain_blobs = false`, and a question beyond the 16 is answered at once without any task being started). The first `CacheHave` wins within one deadline of 300 ms; a peer that did not answer in time is not asked again for 30 s. Only then does the submitter open a fresh connection to the holder (at most 4 such downloads start at once, 3 s to connect) whose first frame is `CacheFetch { key, cache_paths }` (requester path bindings), and the holder replays the entry as an executor would (`Started`, `Output` + chunks, the lines, `Exit { 0 }`); before it sends the first frame it has read and authenticated every blob of the entry, so a damaged entry is an `Error` and never half a result. A node serves at most 8 fetches at once and none when its cache is off or it retains nothing (`retain_blobs = false`; `Error`). All of this is over the normal mutually authenticated connections and is open to farm members only. Any failure is a miss: the job then runs normally. The cache messages were introduced in protocol 6; protocol 10 adds the requester path bindings used by shared replay.

The submitter's four-download limit covers connection establishment and the
entire farm replay, not just its handshake. The private fetch result carries its
download permit with the authenticated link. Replay releases the permit after
closing the peer link, before waiting for wrapper acceptance or a local retry;
connection failure, abandonment and cancellation also release capacity. Waiting
for capacity and connecting still share the same three-second deadline, and
failure to obtain capacity is a normal cache miss.

**Encryption.** The farm's `cache_key` (32 random bytes, made once by `farm create`, stored in `cache.key` through `secfile`, and handed to every joiner in `JoinAccepted`; since protocol 6) is hashed with a context string to the storage key (`blake3::derive_key("crabfarm compile cache storage v1")`). Entry files and cache blobs are XChaCha20-Poly1305 under it, with a random nonce per file and the cache key (entry) or blob hash (blob) as associated data, so an entry cannot be moved under another key. Every member can therefore read entries that other members wrote, and a machine outside the farm cannot. This is separate from the submitter's `blob.key`, which still protects source blobs on peers. A farm created before this change gets its `cache.key` the first time its CA node starts; other members of such a farm have no key and run with the cache off (the node logs why) until they join again.

**Guards.** A cached result is used only when its entry authenticates, every one of its blobs is present, authenticates and has the hash and size the entry names, every output path lies under the job's out-dir (the same rules as a remote result, section 10) and the sizes are within the output caps. Any error means a normal run, counted (`unusable` in `crabfarm status`); a broken entry is deleted and written again by that normal run. Entries are never used across toolchain commit hashes, hosts or targets (they are in the key).

**Space.** The cache keeps its own store, `<cache-root>/blobs` (limit `cache_entries_max_gb`, default 10, least-recently-used eviction every 10 minutes, a hit refreshes the age) and its index `<cache-root>/entries` (kept below 512 MiB the same way). Compiled-result blobs and index entries unused for `cache_max_age_days` (default 3; zero disables age eviction) are also removed during maintenance regardless of size. Last use is recorded using file modification time. Pinned blobs are retained, and missing blobs cause an index entry to be removed on its next lookup. Job-input retention has its own size limit and is not subject to this age policy. The root defaults to `<data>/ccache` and is replaced by the absolute path in the local `cache-location` setting when present. The companion can change this location while the node is stopped, retaining the original folder (Desktop companion).

**Commands and counters.** `crabfarm cache stats` prints the entries, files and bytes on disk and, when the node runs, its hit counters; `crabfarm cache clear` deletes everything the cache holds on this machine (safe while the node runs). `crabfarm status` has a line `compile cache: N hits (L local, F farm), M misses, X of rustc output reused, S stored, V served to peers, U unusable, P local results not cached: they may depend on more than the key covers` (the same line is in `crabfarm cache stats`). Counters (`cache_hit_local`, `cache_hit_farm`, `cache_miss`, `cache_bytes_saved`, `cache_stored`, `cache_served`, `cache_corrupt`, `cache_error`, `cache_rejected`, `cache_farm_asks`, `cache_local_skipped`, `cache_rejected_removed`) are per node start. A miss is counted only for jobs that were eligible and had a key.

**Configuration.** `cache = true`, `cache_entries_max_gb = 10` and `cache_max_age_days = 3` (section 12). `cache = false` stops starting cache lookups, writes and replays on that node. Cache operations already holding a store snapshot may finish; active compiler jobs are not cancelled. Settings > Cache exposes compile caching, job-input retention, stable worktree paths, compiled-results size, job-input size and compiled-results unused age, with a single Apply button. Whole-GB limits use 1,073,741,824 bytes, may be zero, and must fit into a byte count. Apply validates and persists these fields while preserving comments/unrelated settings, then uses the authenticated live-reload acknowledgement and checks the active cache-policy counters; an older node cannot falsely report cache settings applied. A stopped node reports saved-for-next-start; a failed cache open retains the previous policy and admission limits. Runtime counters report configured cache state, effective availability, retention, age and both size limits, so the UI uses active values. Enabling opens a cache lazily when the farm has a cache key; missing keys leave it unavailable, explained in the UI. Disabling the compile cache preserves existing encrypted entries, subject to maintenance limits, and re-enabling reuses the opened store. Disabling retention also gates compile caching; new submissions carry `no_retain` and served jobs run without retention. It requests cleanup of unused input blobs, preserving active pins. Turning caching off is not Clear cache and does not delete stored results immediately.

Changing a storage limit or retention wakes a single tracked background maintenance task immediately after publishing the policy; Apply does not wait for a disk scan. It applies the current limits through the existing blob stores (never reopening the job-input store or losing its pins). Maintenance otherwise runs every ten minutes. Zero trims unpinned blobs on that pass, and pinned excess is reclaimed after jobs release it on a subsequent pass. Compiled-result indices keep their existing 512 MiB bound; entries with evicted blobs are discarded on lookup. Cache-folder relocation retains its stopped-node review/migration flow and is not part of live reload.

**Trust.** Same as the rest of the farm: a member that serves a wrong result can poison another member's build; members trust each other fully (SECURITY.md). What the cache adds is that the result of a job a member ran for another stays readable to every member, so `sensitive` and `local_only` paths are excluded from it entirely.
