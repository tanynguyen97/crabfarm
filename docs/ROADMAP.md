# Roadmap: multi-language build assistance

**Goal:** keep the build on the machine that owns the checkout. That host runs
Cargo or npm, dependency installation, build scripts, final native linking,
packaging, tests and final output publication. Crabfarm accelerates selected
steps with exact result reuse or farm workers when the transfer and queue costs
justify it. A worker owns a task, not the whole build.

## Starting point

- `crabfarm cargo` and `RUSTC_WRAPPER` already keep orchestration local and
  delegate eligible `rustc` work, such as ordinary library compilation and
  some metadata-only checks. A final binary invocation that also links stays
  local in the host-led path; the roadmap does not split that invocation into
  codegen and link. Keep existing library artifact semantics (`rlib`, `rmeta`,
  dep-info).
- Retire whole-project Remote Build and remote linking. Keep the original
  wrapper model: the host delegates individual compiler steps and can finish
  the build itself. Keep proc-macro builds local because they link a library.
- [DESIGN.md](DESIGN.md) describes the behavior of the code it ships with. The
  published v1.2.4 release predates the retirement of Remote Build and remote
  linking. The retirement (section 1, M1) is implemented on this branch and
  is not part of any published release. The new adapters (sections 2 and 3)
  are planned, not current runtime behavior. The
  [explicit Remote Build history](REMOTE-BUILD-HISTORY.md) preserves the
  coordinator milestones and validation.

## 1. Return to assist-only execution

**Decision: remove remote linking.** The [MSVC loopback fixture](../tests/cf28_cache.rs)
passed on one Windows machine with a shared SDK. It verified executable bytes,
local test execution and fallback when the worker disabled linking. The
[independent-machine check](MSVC-MACHINES.md) is still pending, and aggregate
remote job counts cannot establish a linking success rate. The narrow no-debug
profile excludes incremental builds and PDBs, with no demonstrated build-time
gain. Run the entire final `rustc` invocation for binaries and test harnesses
on the host. Keep metadata-only checks eligible for delegation.

Migrate existing remote routes explicitly to wrapper routing. Report affected
repositories and require confirmation before starting local builds: old routes
promised zero local build processes. Reject obsolete commands and settings with
migration guidance. Remove coordinator hosting, workspace approvals, remote
routes and remote-link controls from CLI, management and UI. Disable admission
of whole builds and linking jobs on workers, including requests from old peers.
Retire coordinator and MSVC executable-link handlers, preserving shared compiler
transport and storage. Audit wire compatibility and update DESIGN with the change.

**Gate:** ordinary Cargo builds delegate eligible libraries and metadata while
all native linking runs on the host. Verify process placement, local fallback,
legacy route refusal and ordinary Rust interoperability with older peers.

### M1 status: implementation and loopback gate complete

The M1 implementation is complete on this branch. The loopback gate passed on
one Windows machine. The evidence comes from two different builds:

- **Tagged v1.2.4:** an authentic debug build from tag `v1.2.4`, commit
  `389acf2`, built in a separate detached worktree.
- **M1 debug binaries:** `crabfarm` and `crabfarmd` built from the M1 changes.
  They are not the tagged release.

Each run used disposable isolated homes, distinct loopback ports, static peers,
mutually authenticated TLS and cold copies of `tests/fixture`.

- **Mixed pair (tagged v1.2.4 and M1):** the peers connected. Ordinary library
  jobs (`util`, `core_lib`) were served by the peer in both directions, with
  per-node log evidence. Both builds exited 0.
- **Same-build control (v1.2.4 on both nodes):** it passed in both directions.
- **Host fallback:** `embed` was rejected for a sandbox path in its output and
  rebuilt on the host. In the mixed pair a `derive_mac` job was refused by the
  peer and run locally. Final linking, including the final invocation for
  binaries and test harnesses, stays on the host. Eligible metadata-only
  compiler steps may still be delegated; this smoke did not exercise them
  separately.
- **Verification:** the packages and the UI were checked in segments, not as
  one full-workspace gate run.

Limits: debug builds and a single machine, with no physical hosts. No release
was built, installed or tagged. Timing and load were not measured, and no
claim is made about the installed `1.0.0-rc.9` build.

## 2. Add JavaScript and TypeScript support

Start with a pinned esbuild JS/TS transform: one source file, explicit loader,
target and options, no bundling, plugins or project configuration. The host
resolves packages and runs the build script. Integrate at the transform call
site; keep module resolution and final bundling local. Measure a batch of
independent transforms against the tool's own local parallelism. If individual
jobs are too small, batch them or use local reuse. Test a real JS/TS project
even if HyperFrames uses a different pipeline.

### HyperFrames as a workload

Trace the project's actual `npx` scripts for supported JS/TS transforms. `npx`
launches a package executable, so integrate only where the build exposes a
matching transform. Keep the [HyperFrames render pipeline](https://hyperframes.heygen.com/packages/cli)
local, including Chrome capture and FFmpeg. If the scripts only render, use a
different JS/TS project to evaluate compilation assistance.

### Prove the first adapter locally

Add an explicit CLI task entry point and call it from a JS/TS build script
or integration hook. The adapter owns interpretation of tool options, declared
inputs and outputs, environment allow-list, tool/runtime fingerprint and result
validation. Reuse existing storage primitives where their contracts fit; keep a
separate cache namespace keyed by adapter/version, effective options, all input
contents, relevant environment and execution fingerprint. Undeclared inputs,
network-dependent work and unsupported options are ineligible for replay.

**Gate:** compare output and exit status with the original command. Edits,
deletions and relevant version or option changes invalidate reuse. Failures
publish no partial output. Compare generated JavaScript, requested source maps
and diagnostics with the same local tool and options.

### Offload that task to one compatible peer

Use a typed task request and a locally installed, explicitly enabled worker
adapter. Confirm capability and matching toolchain before any input upload.
Reuse authenticated farm transport, bounded blob transfer, scheduling slots,
process ownership and cancellation. Enforce the adapter contract on both ends;
accept no arbitrary command, shell, package install, ambient environment or
credentials. Enforce `local_only` and `sensitive` policies on inputs and derived
state. Stage and verify declared outputs before committing them on the host.

Missing capability, peer loss or invalid delivery permits a counted local
retry for a replay-safe task. A genuine tool failure returns its diagnostics
and exit status without retrying. An old peer continues to accept compatible
Rust jobs and never receives a new adapter payload it cannot handle.

**Gate:** compare the host-only baseline, local cache, and a physical two-node
run for cold, warm and edited inputs. Include queue, input/output bytes, wall
time, host CPU/RAM and fallback reasons. Test offline/older peers, a disconnect
during transfer, cancellation and bad output delivery. Enable remote execution
for this workflow only if it yields a repeatable useful gain (faster builds or
lower host load without unacceptable latency).

## 3. Add C and C++ support

Start with one compiler family and matching host/worker toolchains. Wrap a
single translation unit compiled with `-c` to an object file. Resolve headers
and generated inputs on the host, verify target, compiler and SDK identity,
and return the object and dependency file. Keep CMake/Ninja, archive creation
and linking local. Fall back for unknown flags, missing headers and unsupported
module or precompiled-header modes. Compare clean and incremental builds after
header changes, including a worker disconnect and a local final link.

## Code changes by ownership

| Area | Planned change |
| --- | --- |
| Root CLI, `src/wrapper.rs` | Keep the Cargo/Rust entry point. Add a separate explicit entry point for the selected task instead of intercepting all `npx` commands. |
| `crates/crabfarm-compiler` | Keep Rust argument, compiler and artifact policy in its existing modules. Implement the selected adapter and its input/output and execution checks separately; extract shared pieces only once both paths need them. |
| `crates/crabfarm-protocol/src/proto.rs` | Add versioned task messages and capability negotiation only for the network milestone. Preserve compatible Rust encodings and add compatibility fixtures. |
| `crates/crabfarm-node/src/{scheduler,executor}.rs`, `src/exec/` under that crate | Add placement by task capability and transfer cost; dispatch to a typed worker handler. Share admission, lifecycle and transfer infrastructure rather than routing non-Rust tasks into the rustc runner. |
| `crates/crabfarm-storage`, `crates/crabfarm-management`, `ui/` | Reuse blob storage and report task timing and fallback reasons. Add explicit opt-in and CLI visibility first; expose stable settings and status in UI after the pilot. |

Extract shared task handling as the JS/TS and C/C++ adapters demonstrate the
need. Keep each tool's eligibility and output checks independent.
