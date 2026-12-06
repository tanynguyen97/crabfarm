# Build delegation and performance roadmap

Status: proposed, 2026-12-06. These items describe future work, not supported
behavior. [DESIGN.md](DESIGN.md) remains the specification for implemented
behavior; update it with each behavior change.

The goal is to delegate more useful Cargo work while preserving equivalence to
local compilation, then reduce the overhead of preparing, placing and replaying
that work. Judge performance by total build time, not the number of remote jobs.
Correctness is the first gate. Broader crate eligibility and remote linking take
priority over broad cache and input optimizations.

## Current baseline

- Library and same-host proc-macro compilation are already remote candidates.
  Binaries, test harnesses, `staticlib`, `cdylib` and `dylib` are rejected by the
  classifier regardless of whether the requested outputs actually require linking.
- Incremental compilation stays local by default. The existing explicit
  `remote_incremental = "strip"` option removes incremental state from the remote
  invocation; it does not distribute or preserve incremental state on a peer.
- Generated inputs are supported in some cases. Embedded local paths, unknown
  dependency artifacts and undeclared environment dependencies can force fallback.
- Scheduling uses available slots and upload cost. All nodes currently advertise
  the same per-slot speed. Explicit build modes also influence placement.
- Input reuse, result caching, fallback counters and job activity already exist.
  Eligible registry libraries can share results across worktrees on Windows x64
  MSVC, subject to the existing compiler and path-policy restrictions.
- The executor already runs a linker for proc macros. This is a starting point
  for broader linking, not proof that arbitrary executable linking is equivalent.

## Delivery order

| Batch | Work | Dependency and purpose |
| --- | --- | --- |
| 1 | Correctness safeguard, timing baseline and actionable fallback guidance | Establish a safe starting point and identify the largest blockers. |
| 2 | Broader library eligibility and metadata-only binary/test compilation | Expand delegation without introducing final executable linking. |
| 3 | Controlled same-host executable and test-harness linking | Delegate the final crate invocation, returning runnable artifacts. |
| 4 | More library output types and compiler drivers | Extend verified execution to static/shared libraries, Clippy and custom targets. |
| 5 | Learned placement, broader cache sharing and input preparation optimization | Use measured costs to make the expanded delegation worthwhile. |
| Later | Remote incremental state, build-script execution and split compilation/linking | Separate research work with substantially larger equivalence requirements. |

Timing collection and fallback presentation can proceed alongside eligibility
work. Scheduler improvements can move earlier if the baseline identifies poor
placement as a major cost. Each batch should contain independently reviewable
changes rather than one change covering every item.

## Batch 1: correctness and evidence

### Proc-macro input safeguard

Add a regression for a macro that optionally reads a file outside shipped inputs.
The macro may succeed remotely without that file while producing a different
result locally, so remote success alone is insufficient proof of equivalence.

Introduce an explicit strict policy that keeps crates with a proc macro in their
dependency closure local until the relevant inputs can be verified. Make the
coverage/performance tradeoff visible. Investigate declared macro inputs plus
file-access enforcement afterward; declarations or dep-info alone do not prove
that arbitrary native macro code reads nothing else.

Acceptance: changing the optional file cannot yield an accepted different remote
result or stale replay under the strict policy. Exercise direct execution and cache
replay. Do not claim this initial policy eliminates the gap in other modes.

### Timing baseline

Record bounded timings for input preparation, cache lookup/replay, connection,
reservation wait, upload, sandbox preparation, compilation, output transfer and
local retry. Distinguish cache hits from compiler runs and successful remote runs
from attempts that ultimately fall back. Reuse existing input-reuse and fallback
counters instead of inventing estimates of time saved from byte counts.

Compare a small fixed set of representative local/remote builds with cold and
warm caches. No load tests or CPU-burning benchmark suite is required.

Acceptance: a build report identifies the dominant stages, eligibility blockers
and actual end-to-end difference. Capture only permitted names, sizes, shortened
hashes and timings; never job contents, environment values or credentials.

### Actionable fallback guidance

Rank existing fallback reasons and explain specific next steps in management,
CLI and UI: incremental profile settings, missing toolchains/targets, dependency
artifacts not recorded through the wrapper, declared input requirements and
explicit environment forwarding where permitted. Distinguish intentional local
work from failed delegation; do not suggest weakening security checks.

Acceptance: users can identify the largest blocker and its remedy, with an
explanation when the invocation is intentionally unsupported. Existing counters
must not be presented as a complete history of jobs that bypassed the node.

## Batch 2: more crates without final linking

### Broader library eligibility

- Improve dependency recording for relevant local and pipelined invocations so
  their downstream libraries are not unnecessarily blocked as unknown.
- Support explicitly declared extra file inputs for eligible crates, including
  generated inputs where their path use can be mapped and verified.
- Explain the existing incremental-strip option in the CLI/UI. Keep it an
  explicit choice, and measure the loss of local incremental reuse.
- Expand supported flags only with argument parsing, peer guard checks and
  equivalence evidence for each addition.

Acceptance: representative workspace/debug and generated-input fixtures newly
run remotely, changed inputs invalidate reuse, and missing or changed dependency
artifacts still cause counted local fallback. Do not learn a new trusted baseline
from an unexpectedly changed dependency or rewrite arbitrary generated source to
make it appear portable.

### Metadata-only binaries and test harnesses

Base eligibility on the requested outputs as well as crate type. Admit supported
binary and test-harness invocations that emit only metadata/dep-info and do not
perform final linking. Handle actual Cargo invocation spellings, including omitted
crate types, in both classification and artifact planning.

Acceptance: `cargo check` and `cargo check --tests` fixtures delegate their newly
eligible units, preserve diagnostics and Cargo freshness, and handle proc-macro
and environment dependencies under the same correctness policy. Invocations that
request final linking remain outside this batch.

## Batch 3: remote executable linking

Delegate the entire final `rustc` invocation, including its linker child. Keep
Cargo orchestration and test execution on the submitting machine:

```text
Local Cargo
  -> source, generated inputs, dependency artifacts and verified link inputs
  -> compatible peer: rustc -> linker
  -> executable and required companion artifacts returned atomically
  -> local Cargo continues; tests run locally
```

Start opt-in with one controlled same-host/target environment, initially simple
binaries and test harnesses without arbitrary external native libraries, linker
scripts or custom linker flags. Windows x64 MSVC is a candidate for the first
configuration, subject to verifying its linker and SDK inputs.

- Define a linking compatibility profile covering compiler/sysroot, target and
  ABI, linker identity, SDK/system libraries and all effective linking inputs.
  A matching Rust release and commit hash alone is insufficient.
- Require the requested verified linker. The current behavior of dropping an
  unavailable custom linker must not apply to the new linking mode.
- Extend classification, peer guards, artifact naming, dependency planning,
  output validation and any result-cache identity together. Keep new link jobs
  out of result caching until the full key and output coverage are verified.
- Return every required artifact, including debug symbols and import libraries
  where applicable. Proc-macro output exemptions are not automatically valid for
  executable debugging or dynamic-library consumers.
- Retain atomic output staging, bounded authenticated transfers, owned process
  trees, cancellation and timeout behavior for rustc and linker children.

Acceptance: independent local and remote controlled builds produce equivalent
artifacts, diagnostics and debug paths; compare bytes where deterministic.
Executables and test harnesses run on the submitting machine, including after
cache replay once enabled. A successful run alone does not establish equivalence.
Incompatible profiles, unsupported flags, absent native inputs, interrupted
transfers and rejected outputs trigger counted local fallback.

## Batch 4: output types and drivers

### Static and shared libraries

Add `staticlib` first, validating archive assembly and bundled native inputs.
Then add `cdylib` and `dylib` as separate changes with verified import/export
artifacts, install names, runtime search paths and dynamic dependency behavior.

Acceptance: a local consumer links against each returned output and runs locally;
artifact and diagnostic equivalence checks pass. Unknown native dependencies or
unsupported loader/path behavior force local execution.

### Clippy and custom targets

Treat Clippy as a distinct driver with verified driver/toolchain inputs and
lint behavior. Never replace a Clippy invocation with plain rustc. Hash custom
target specifications, declare referenced tools and include them in execution
compatibility and cache identity.

Acceptance: remote Clippy matches local diagnostics and exit behavior; edits to
a custom target specification invalidate results. Unknown drivers, incomplete
target environments and mismatched tool installations remain local.

## Batch 5: reduce the cost of expanded delegation

### Learned job placement

Learn peer throughput and per-invocation cost from real compiler runs, separating
cache replay, queue/transfer time and failed attempts. Estimate completion time
including preparation, upload and output costs. Use bounded history, uncertainty
and safe defaults for new peers. Preserve explicit local/remote mode semantics
and existing adaptive resource admission.

Acceptance: automatic placement improves representative total build times,
keeps small jobs local when appropriate, and handles stale/missing measurements
without starvation or unstable placement.

### Broader result sharing

Validate the existing stable-path policy independently on Linux/macOS first.
Then evaluate differing registry homes, workspace sources, generated inputs,
native dependencies and proc macros as separate extensions. Stable mappings must
apply consistently to local, remote, fallback and cache replay execution.

Acceptance: different worktree paths reuse eligible results that match an
independent local compiler run, with correct debug/source paths, diagnostic
rendering, Cargo freshness and input invalidation. Ambiguous mappings are refused;
never patch binary artifacts to conceal path differences.

### Input preparation and sandbox cost

Use timing evidence to reduce repeated scanning, hashing and sandbox writes.
Input hashing and missing-blob transfer reuse already exist. Smaller input sets
are eligible only when dependency coverage and newly introduced reads can be
verified, with special care for proc macros and generated files.

Acceptance: cold/warm preparation time decreases without missing source changes,
new files, generated inputs or dependency changes. Do not optimize by trusting
historical dep-info as a complete statement of future reads.

## Later research

- Remote incremental state: compiler-compatible state, stable paths, concurrent
  ownership, invalidation and transfer cost. Incremental stripping is not this.
- Build-script execution: Cargo runs build scripts outside the normal rustc job
  boundary; scripts can inspect the machine, read arbitrary files and run tools.
  This needs a broader orchestration and declared execution-environment design.
- Split remote code generation/local linking: compiler intermediates, link-step
  reconstruction, LTO and intermediate-transfer cost. Whole-invocation linking
  is the initial path because it fits the existing wrapper architecture.
- Cross-host linking, broader network reachability and toolchain prewarming:
  pursue after measured demand and independent environment-equivalence evidence.

## Ownership and verification

Implementation belongs in the owning packages:

- `crabfarm-compiler`: classification, path/input policy, guards and toolchain or
  driver verification.
- `crabfarm-node`: scheduling, preparation, execution, transfers and activity.
- `crabfarm-storage`: input/dependency persistence and complete result-cache keys.
- `crabfarm-protocol` and `crabfarm-net`: canonical capability/message contracts
  and authenticated transport when needed.
- `crabfarm-management`: reports, explanations and explicit configuration;
  `ui/` remains presentation through management. Root wrapper orchestration
  remains in the application.

Preserve public re-exports and package boundaries. Capability negotiation must
prevent unsupported jobs from reaching older peers; bump `PROTO_VERSION` for any
incompatible wire change. Use mutually authenticated TLS 1.3, including throwaway
farm tests. Never change persistent environment, services, startup settings or
machine-local Cargo configuration automatically.

For each behavior change, first demonstrate its new regression failing on broken
code, then run package-appropriate checks through the existing crabfarm wrapper.
Use independent compiler-equivalence and local-consumer fixtures for broader
eligibility, linking and shared-cache changes. Test rejection and fallback as well
as success. Update `DESIGN.md` in the same implementation change.

Before handoff, preview and run `sh scripts/verify.sh --dry-run` followed by
`sh scripts/verify.sh` against the appropriate base. UI checks use the isolated
worktree helper and require stopping only that worktree's recorded UI first.
See [CONTRIBUTING.md](CONTRIBUTING.md) for the verification gate and test ownership.
