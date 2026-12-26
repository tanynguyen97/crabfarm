# Distributed compilation: batch history and investigations

This is the record of the original per-`rustc` delegation plan, including probe
commands, results and unresolved blockers. Batch numbers below refer to that plan.
For current priorities and delivery order, see the [Crabfarm roadmap](ROADMAP.md).

Status: Batch 1 is complete. Batch 2 delivered local recording for incremental
libraries, operator-declared extra inputs, and metadata-only binary and test
harness delegation. Batch 3 now supports an opt-in Windows x64 MSVC linking
profile with verified ordinary Rust dependency closures; debug outputs remain.
[DESIGN.md](DESIGN.md) remains the specification for implemented behavior;
update it with each behavior change.

The goal is to delegate more useful Cargo work while preserving equivalence to
local compilation, then reduce the overhead of preparing, placing and replaying
that work. Judge performance by total build time, not the number of remote jobs.
Correctness is the first gate. The batch priorities below are historical;
the current roadmap retires remote linking and prioritizes additional languages.

## Current baseline

- Library and same-host proc-macro compilation are already remote candidates.
  Binary and test-harness checks can delegate metadata and dep-info. Final
  executable linking stays local by default; both nodes can opt in to the
  supported Windows x64 MSVC profile with recorded Rust dependencies. `staticlib`, `cdylib` and
  `dylib` outputs stay local.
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

| Batch | Status | Work | Dependency and purpose |
| --- | --- | --- | --- |
| 1 | Complete | Correctness safeguard, timing baseline and actionable fallback guidance | Establish a safe starting point and identify the largest blockers. |
| 2 | Local recording, extra inputs and metadata-only units done | Broader library eligibility and metadata-only binary/test compilation | Expand delegation without introducing final executable linking. |
| 3 | Controlled Rust dependency-closure profile implemented | Controlled same-host executable and test-harness linking | Delegate the final crate invocation, returning runnable artifacts. |
| 4 | Planned | More library output types and compiler drivers | Extend verified execution to static/shared libraries, Clippy and custom targets. |
| 5 | Investigated placement | Learned placement, broader cache sharing and input preparation optimization | Use measured costs to make the expanded delegation worthwhile. |
| Later | Research | Remote incremental state, build-script execution and split compilation/linking | Separate research work with substantially larger equivalence requirements. |

Timing collection and fallback presentation can proceed alongside eligibility
work. Scheduler improvements can move earlier if the baseline identifies poor
placement as a major cost. Each batch should contain independently reviewable
changes rather than one change covering every item.

## Batch 1: correctness and evidence

### Proc-macro input safeguard

Implemented: **Settings → Builds → Proc-macro inputs** lets you select
Sandbox (default) or Strict on the submitting node. The choice is saved as
`proc_macro_policy` and applies to new submissions without a restart. Strict
keeps direct and transitive proc-macro consumers local and skips local/farm
result lookup and storage for those jobs. Unknown or
changed dependency closures also stay local. The existing `"sandbox"` default
retains its known optional-file gap. Status, status watch and the UI show the
policy and its delegation/reuse cost. `tests/cf28_cache.rs` covers an optional
outside-file read and a live policy change both with caching disabled and with
previously seeded local and farm entries. See [DESIGN.md section 16](DESIGN.md#16-compile-cache-cf-28) for the
policy and its limits.

Remaining investigation: declared macro inputs and file-access enforcement.

Declarations or dep-info alone do not prove that native macro code reads
nothing else.

### Timing baseline

Implemented: `crabfarm cargo` build commands print reports by default: Cargo wall
time, measured stage totals, input reuse, cache hits and ranked local decisions.
It separates accepted remote work, unused attempts, cache replay and local
retries. Each save prunes private aggregate reports at least seven days old
and evicts oldest reports above 1 MiB or 1,000 records. Set
`CRABFARM_BUILD_REPORT=0` to suppress printing and saving. The cold, warm and
Cargo-fresh integration test checks default reporting, history, opt-out and
that a failed save preserves Cargo's status. See
[DESIGN.md section 13](DESIGN.md#13-observability) for the limits.

The light baseline uses the same release workspace and clean Cargo target for
four builds: one node and two loopback nodes, each with a cold and a warm crabfarm
cache. It exercises plain libraries, a proc macro and its consumer, a build-script
input and an intentional remote retry. To reproduce, set
`CRABFARM_COMPARE_FIXTURE=1` and run
`cargo test -p crabfarm --test cf28_cache --locked a_clean_rebuild_is_served_from_the_cache -- --nocapture`.

Two Windows x64 MSVC runs (two Cargo jobs, one local slot) measured cold
local/remote times of 2.37/3.13 s and 2.95/2.52 s; warm times were 1.33/1.53 s
and 1.13/1.25 s. Cold placement results varied with machine conditions. In both
runs, compilation (1.17–1.49 s summed across four accepted jobs) and output
receipt (0.95–1.00 s) were the largest measured cold remote stages. One job
retried locally after an embedded sandbox path was detected. On both warm
remote runs, five local result hits replaced peer compilation, and cache lookup
and replay dominated. These are loopback observations for a tiny fixture; they
do not predict LAN speedups.

### Actionable fallback guidance

Implemented: shared management guidance ranks observed local decisions by count
in status, status watch, default build reports and UI Activity. Each reason has
an explanation and next step, distinguishing intentional local restrictions and
placement from blocked delegation and local retries. Remedies cover incremental
profiles, the explicit strip option and its reuse cost, toolchain/target inspection
and installation, wrapper dependency recording, generated/native input coverage,
and explicit permitted environment forwarding. The guidance points to the submitting node’s extra input declarations and keeps
strict macro rules and equivalence checks in force. Counted strict-policy decisions are split from generic `NotEligible`
without double-counting. `NoPeer` does not claim a particular missing toolchain.
Build reports use interval deltas; all surfaces explain that node bypasses and
build scripts are outside the observed rustc history. See
[DESIGN.md section 13](DESIGN.md#13-observability).

## Batch 2: more crates without final linking

### Broader library eligibility

- Implemented for supported incremental libraries: keep the producer local and
  record its verified artifacts through authenticated IPC before Cargo releases
  pipelined consumers. A debug workspace fixture delegates the downstream
  library, checks local linking and Cargo freshness, and rebuilds after input
  changes. Unsupported local commands remain outside this recording path. See
  [DESIGN.md section 4](DESIGN.md#4-discovery-membership-and-load-balancing).
- Implemented: submitting operators can approve individual extra files by exact
  package in `[[extra_inputs]]`. A loopback fixture builds with a generated file
  outside the package, invalidates exact results after a same-size edit and
  falls back when a declaration is missing or a file is protected. See
  [DESIGN.md section 12](DESIGN.md#12-configuration-configtoml).
- Implemented: CLI/UI fallback guidance explains the existing incremental-strip
  option as an explicit choice and warns about its local incremental reuse cost.
  Remaining measurement: quantify the loss of local incremental reuse.
- Implemented: ordinary libraries accept the stable `-C no-vectorize-loops`
  and `-C no-vectorize-slp` switches, independently or together. Complete short/
  long argument parsing preserves spelling and order; classifier and peer guard
  reject explicit values and forged paths. An authenticated loopback fixture
  compares rlib, metadata and dep-info with independent local compilation and
  checks exact replay plus flag/source invalidation. See
  [DESIGN.md section 5](DESIGN.md#5-classifying-a-rustc-invocation-wrapper).
- Expand further supported flags only with argument parsing, peer guard checks
  and equivalence evidence for each addition.

Acceptance: representative workspace/debug and generated-input fixtures newly
run remotely, changed inputs invalidate reuse, and missing or changed dependency
artifacts still cause counted local fallback. Do not learn a new trusted baseline
from an unexpectedly changed dependency or rewrite arbitrary generated source to
make it appear portable.

### Metadata-only binaries and test harnesses

Implemented: classification and the executing-peer guard admit a single binary
or supported test-harness invocation only when the explicit requested outputs
are metadata/dep-info. Omitted crate types use rustc's binary default, and zero-byte
binary/test metadata is required for acceptance but never recorded as an extern
library product. Exact result caching includes the original invocation; worktree
sharing remains restricted to libraries. Protocol 14 gates the new eligibility.

The loopback fixtures cover `cargo check`, `cargo check --tests`, diagnostics,
Cargo freshness, clean-target exact replay, independent local metadata comparison,
proc-macro compilation, live Strict policy and environment rejection/learning.
Classifier and peer-guard regressions preserve rejection of executable linking,
static/shared outputs and unsupported combinations. See
[DESIGN.md section 5](DESIGN.md#5-classifying-a-rustc-invocation-wrapper).

## Batch 3: remote executable linking (historical; retired in milestone 1)

This section records the former controlled-linking experiment. It is not a
current capability or setup path: final executable and test-harness linking is
host-only, and old whole-project routes are refused pending explicit migration.

Delegate the entire final `rustc` invocation, including its linker child. Keep
Cargo orchestration and test execution on the submitting machine:

```text
Local Cargo
  -> source, generated inputs, dependency artifacts and verified link inputs
  -> compatible peer: rustc -> linker
  -> executable and required companion artifacts returned atomically
  -> local Cargo continues; tests run locally
```

Start opt-in on Windows x64 MSVC with the bundled `rust-lld.exe`, zero debug
info and exactly `/Brepro` and `/DEBUG:NONE` as additional linker flags. Keep
custom linker flags, PDB-producing profiles, native dependencies outside the
verified toolchain and SDK, and proc-macro consumers outside the first profile.
Do not add these flags to existing builds automatically: the local and remote
invocations must use the same profile explicitly.

The [independent baseline](../scripts/probe-msvc-linking.ps1) can be run with
`pwsh -NoProfile -File scripts/probe-msvc-linking.ps1`. With Rust 1.100.0,
Visual Studio 2022 Build Tools and Windows SDK 10.0.20348.0, a simple binary
and test harness built in separate directories produced byte-identical `.exe`
files with the controlled flags, matching dep-info after path mapping, and
both ran from the submitting directory. Without `/DEBUG:NONE`, both emitted
PDBs even with `debuginfo=0`; `/Brepro` alone still yielded different executable
and PDB bytes across directories. This baseline exercises the compiler and
linker on a single machine. It does not validate farm transfer or a second
installation.

The linker's reproduction archive also showed implicit inputs from three
installations: Rust's standard-library archives, MSVC runtime import libraries
such as `vcruntime.lib`, and Windows SDK import libraries such as `kernel32.lib`
and `ucrt.lib`. An invocation with no Cargo `-l` arguments still requires these
files. Implemented: a bounded, ordered profile verifies
linker search roots and compiler, linker, sysroot and native library contents. Both ends resolve the profile from their own installations; a request supplies
only its fingerprint, and the executor substitutes its locally verified linker.
The reproduction archive checks the libraries actually opened before any artifact
notices are released. Results bypass caches, and PDBs or other unexpected outputs
are rejected. Protocol 15 gates these jobs.

The loopback fixture now checks local/remote executable equivalence, diagnostics,
local test execution, freshness, clean rebuilds without cache reuse, and counted
fallback when a peer disables linking. A relocated same-version toolchain produces
identical binary and test executables, while linker replacement/removal and
same-size native-library changes invalidate profiles. See
[DESIGN section 5](DESIGN.md#5-classifying-a-rustc-invocation-wrapper) for opt-in
configuration and the initial restrictions. These tests share one physical
machine's SDK; differing SDK contents require exact profile agreement.

Implemented next slice: explicit ordinary Rust externs use the recorded linking
closure (including transitive pipelined metadata's sibling rlibs). The executor
rejects bundled native archive members and proc-macro inputs, and checks opened
dependency rlibs against shipped hashes. The loopback fixture now links and runs
a binary/test using a two-library chain against an independent local build.
Debug/companion investigation is reproducible with
`pwsh -NoProfile -File scripts/probe-msvc-debug-companions.ps1`; add
`-RequireEquivalent` to demonstrate the currently failing readiness gate. On
Rust 1.100.0 / LLVM 23.1.5, both binary and test no-debug controls matched and
ran locally. Implicit PDBs at debug=0, full debug=2, and a basename PDB override
all produced differing EXE/PDB bytes; PDBs contain worker output, linker-command
and random rustc temporary-object paths despite source remapping. A basename
CodeView path alone does not solve this. Explicit export without debug produced
an additional byte-identical `.lib`, but no validated consumer or complete
artifact contract. All these unsupported flags still fall back locally; no
runtime behavior is expanded. The script retains manifests/files for debugger
inspection and bounds each owned child to 120 seconds. It is an independent
single-machine probe, not a farm/Cargo/debugger equivalence test.

Implemented bounded prerequisite: executable artifact plans are now exact,
complete and limited to 64 normalized destinations. The classifier rejects
colliding destinations; executor and submitter reconstruct the plan independently
and reject input/output overlap. Duplicate announcements, aliases, missing files
and unexpected PDB/LIB/EXP companions cannot publish a result. The submitter holds
all link artifact notices (including early dep-info) until every required transfer
has finished successfully; rejected results clean up owned staging files and
failed links discard artifact notices while retaining diagnostics. A new
receiver regression failed on the old missing-output acceptance and passes on the
fix, with complete-result publication ordering and rejection cases. Plan tests
cover size limits and Windows case/normalization and file/directory collisions.
This implements safe artifact-set handling for the existing no-debug profile;
it does not admit debug or export flags or validate PE/PDB contents. Existing
`-o` and explicit emit-path restrictions remain local, and link caches stay off.

Exact blocker: no demonstrated canonicalization of the linker's physical and
random temporary debug records, nor structural PE/PDB identity and local
source-debugging validation. Do not copy the proc-macro PDB/EXP exemptions into
executable linking. Before supporting exports, explicitly plan and validate
import libraries/EXP and exercise a real local consumer; before supporting debug,
prove matching PE/PDB records and source resolution in a debugger after transfer.
See [DESIGN section 5](DESIGN.md#5-classifying-a-rustc-invocation-wrapper).

Broader native-input investigation is now reproducible with
`pwsh -NoProfile -File scripts/probe-msvc-native-inputs.ps1`; `-RequireReady`
intentionally fails. Plain bundled C COFF objects produced byte-identical binary
and test executables, matching mapped dep-info and successful returned execution
on this Windows/Rust 1.100.0 installation. A directive-bearing object, however,
requests an additional `companion.lib` using `.drectve /DEFAULTLIB`; identical
shipped rlibs link locally but fail in the worker directory without that file,
which rustc dep-info does not record. The bounded probe retains JSON, directives,
archive member listings, reproduction archives and diagnostics. A real-object
regression fails if `native.obj` is naively allowed, and the authenticated chain
fixture exercises an existing-profile SDK import (`GetCurrentProcessId`).

Implemented prerequisite: the compiler library now checks `.rcgu.o` contents as
bounded standard AMD64 COFF, including section/symbol/relocation ranges, auxiliary
symbol counts and long section names. Nonempty `.drectve` payloads are rejected;
renaming a directive-bearing object to rustc's suffix cannot bypass this check.
Archive names, duplicate members and padding are also checked. Synthetic malformed
fixtures and a compiler-produced Rust rlib cover the accepted structural subset;
the renamed-object regression fails on the prior suffix-only guard.

Exact blocker: no complete hashed native-input contract/provenance for bundled or
extracted members, directive closure, or validated broader COFF profile. Do not
admit arbitrary `.obj`/`.o` names, trust location in the sandbox as provenance,
or treat a successful plain-object run as coverage. Keep native bundling, unknown
inputs, proc macros and debug companions local and executable caching disabled.
The probe is single-machine evidence, not native-input farm admission or
independent-machine validation; see DESIGN section 5 for the required next gate.

Remaining in this batch: implementing debug/companion outputs once those blockers
are resolved, broader native inputs, and
independent-machine validation. Run the chain fixture on two physical Windows
machines with identical verified profiles before claiming that validation; the
current fixture uses authenticated loopback nodes and one installed SDK. No speedup claim.
The bounded [physical-machine procedure](MSVC-MACHINES.md) and
`scripts/validate-msvc-machines.py` now provide a reproducible next gate: production
profile identities, isolated mutually authenticated farm setup, a two-library
binary/test chain, exact executable/dep-info hashes, structured diagnostics,
returned local execution, freshness/clean rebuilds, and counted disabled-peer
fallback. The fixture uses the freshly verified compiler and a disjoint evidence
tree. Both directions require signed operator evidence tying the independent
physical profiles to the authenticated workers, the fixture activity, and the
specific disabled-linking refusal. **Still pending:** this session sees an online
Windows farm peer but has no remote-management access to prepare its isolated home or inspect its
SDK/profile and worker evidence. Existing shared farm configuration is untouched;
no physical-machine equivalence is claimed and admission remains unchanged.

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
Investigation landed, admission blocked: run
`pwsh -NoProfile -File scripts/probe-msvc-staticlib.ps1` on pinned Rust 1.100.0
Windows x64 MSVC with Visual Studio C++ tools. Every owned child has a 120-second
bound; the unique temporary evidence directory retains artifact hashes/member
listings, directives, native-static-libs/consumer diagnostics and JSON results.
Rust-only and plain native-object archives have identical LIB bytes, mapped
dep-info and diagnostics; returned-only archives link/run through local Rust
C-ABI consumers with identical executable bytes. Observed outputs are LIB and
dep-info, without PDB/EXP. This is one-machine compiler evidence, not delegation
or validation of C/C++ consumer driver environments.

Exact blocker: a bundled `/DEFAULTLIB:companion.lib` object assembles successfully
on both sides into identical archives, but the companion is absent from archive
membership/dep-info. The submitter consumer links/runs and the returned-only
consumer fails. `-RequireReady` intentionally fails. Keep production staticlib
classification/peer guards and cache restrictions unchanged. Mutation-tested
regressions reject borrowing the executable profile; authenticated loopback
clean builds delegate only the Rust dependency, never the staticlib attempt.
The bounded archive/standard-AMD64 COFF checks in Batch 3 are an implemented
prerequisite in the executable rlib guard, with nonempty directives refused. They
do not validate staticlib assembly or expand native admission. Next acceptance
still requires validation of the declared archive/COFF profile, complete hashed
native/member provenance and consumer closure, a verified archive assembly
tool/environment contract, complete artifact planning/publication and supported
local consumer/diagnostic equivalence. Unknown native inputs, debug/LTO variants
and unsupported profiles stay local. See DESIGN section 5 for the precise gate.

Cdylib investigation landed separately; admission remains blocked. Run
`pwsh -NoProfile -File scripts/probe-msvc-cdylib.ps1` on pinned Rust 1.100.0
Windows x64 MSVC with Visual Studio tools. Owned children are bounded to 120
seconds; retained evidence includes import/export/header inspection, artifact
hashes, diagnostics and a JSON report. Rust-only and plain-COFF DLL controls
match DLL/import-library bytes, mapped dep-info/diagnostics and local consumer
executable bytes. Observed outputs are DLL, DLL.LIB and dep-info, without EXP/PDB.
Returned outputs support local import-linked and explicit-loader consumers from
unrelated working directories. This is not farm admission or C/C++ driver proof.

Exact blocker: identical companion import libraries permit identical DLL links
without the companion runtime DLL. Dep-info omits that DLL. Restricted absolute
`LoadLibraryExW` fails with error 126 despite the companion in cwd; supplying it
beside the returned DLL restores import-linked and explicit-loader execution.
`-RequireReady` intentionally fails. Keep cdylib classifier/peer guards and cache
policy unchanged; mutation-tested unit coverage and authenticated loopback clean
rebuilds prove the library stays local while its Rust dependency delegates.
Next acceptance requires bounded complete DLL/import/export/debug artifact
publication, native input and transitive runtime-DLL content provenance, declared
loader search policy, peer enforcement, equivalence and counted safe fallback.
Unknown loader behavior, delay imports, forwarded exports, native dynamic loading
and debug/LTO variants remain unsupported. See DESIGN section 5 for limits.

Rust `dylib` investigation landed separately; admission remains blocked. Run
`pwsh -NoProfile -File scripts/probe-msvc-dylib.ps1` on pinned Rust 1.100.0
Windows x64 MSVC with Visual Studio C++ tools. Owned children have 120-second
bounds; retained JSON includes compiler/std hashes, DLL/import-library manifests,
headers/imports/exports, diagnostics and local Rust consumer/load results.
Observed outputs are DLL, DLL.LIB and dep-info (no EXP/PDB). Import libraries and
mapped dep-info/diagnostics match, but DLL bytes differ even with source remapping.
Static-std dylibs load but normal Rust consumers reject duplicate runtime
dependencies. Dynamic-std/unwind controls pass local Rust `String` consumers with
equal consumer executable bytes only after runtime DLLs are provided.

Exact blockers: restricted absolute loading fails with error 126 without std;
std is absent from dep-info, and a transitive Rust dylib additionally requires
its exact runtime DLL. Same-source/API dependencies with different Rust metadata
identities are rejected. This is not cross-compiler ABI proof; only the installed
pinned compiler/runtime is tested. `-RequireReady` intentionally fails. Classifier,
peer and cache guards remain unchanged; mutation-tested guard coverage and
authenticated loopback clean rebuilds keep dylib local while its rlib delegates.
Next acceptance needs proven compiler/metadata/panic/runtime compatibility,
complete transitive hashed runtime/native closure and loader policy, complete
artifact planning/publication and DLL/diagnostic equivalence. Cross-machine or
cross-version Rust ABI, other platforms' install names/rpaths, debug/LTO and
unknown dynamic loads remain unsupported. See DESIGN section 5 for the gate.

Acceptance: a local consumer links against each returned output and runs locally;
artifact and diagnostic equivalence checks pass. Unknown native dependencies or
unsupported loader/path behavior force local execution.

### Clippy and custom targets

Clippy investigation is complete as a bounded **blocked** slice, not remote
admission. Run `pwsh -NoProfile -File scripts/probe-clippy-driver.ps1` with pinned
Rust 1.100.0 plus Clippy. Five real-driver cases compare local versus wrapped
JSON diagnostics/stdout/exit status: warning, denied lint, `CLIPPY_ARGS` denial,
and configuration threshold changes. Plain rustc succeeds where Clippy rejects,
proving substitution is unsound. A listening IPC fixture verifies no Clippy
submission; mutating the non-rustc guard makes that regression fail. The probe
retains evidence and hashes (DLL inventory is not a runtime-closure proof);
`-RequireReady` intentionally fails. See DESIGN's Clippy driver investigation.

Remaining blockers: an explicit authenticated driver capability and independently
verified component/toolchain/runtime identity; complete lint configuration search
and absence tracking plus typed environment/Cargo inputs; driver-aware cache
identity; actual peer diagnostics/artifact/exit equivalence and safe retry tests.
The current peer always launches rustc and cannot execute Clippy correctly.
Keep local `NonRustcDriver` fallback, original driver/arguments/environment and
inner wrapper. This does not establish Cargo Clippy orchestration, fix mode,
custom drivers, cross-host support, or custom target admission.

Treat Clippy as a distinct driver with verified driver/toolchain inputs and
lint behavior. Never replace a Clippy invocation with plain rustc. Hash custom
target specifications, declare referenced tools and include them in execution
compatibility and cache identity.

Custom-target investigation is also **blocked**, not admission. Run
`pwsh -NoProfile -File scripts/probe-custom-target.ps1` on pinned Rust 1.100.0
Windows x64 MSVC. Stable rejects JSON targets; explicitly experimental rustc
children alone use process-local bootstrap/unstable options. Same-path feature
edits change cfg, derived-target metadata cannot use installed built-in std,
and a minimal `no_core` experiment exposes a JSON-embedded missing linker.
Evidence is retained; `-RequireReady` intentionally fails. There is no successful
remote compile/link or equivalence claim.

Classifier and independent peer regressions cover target-option spellings and
forged structured paths, and fail when target detection is disabled. Toolchain
tests retain custom path/name cache and compatibility exclusion across file edits;
`RUST_TARGET_PATH` remains non-forwardable. See DESIGN for exact observations.
Remaining work: supported schema/stability policy, resolved spec content identity,
discovery/absence and referenced-tool/object/script/SDK closure, verified custom
sysroot/compiler compatibility, explicit protocol/peer validation and artifact
plans, content/tool-aware cache invalidation and authenticated equivalence tests.
Hashing only the JSON is insufficient. Preserve local-only custom-spec guard;
this does not expand custom-target installation or stable compiler support.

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

The scheduler still uses deterministic slot and upload scoring. The loopback
probe exercises the observed accounting split with accepted remote jobs, a
sandbox-path rejection and local retry, and warm cache replay. It checks raw
same-instance counter deltas through authenticated status as well as output and
freshness behavior. For a fixed two-job comparison of cold and warm fixture
builds, set the process-local `CRABFARM_COMPARE_FIXTURE=1` and run
`cargo test -p crabfarm --locked --test cf28_cache a_clean_rebuild_is_served_from_the_cache -- --exact --nocapture`.
The optional baseline disables the inner cache wrapper only inside fixture
builds. It uses two loopback nodes on one physical host and asserts counts and
outputs without timing thresholds.

One Windows x64 loopback run measured 5.299/5.073 s for cold/warm local
and 6.562/4.974 s for cold/warm remote Cargo wall time. The cold remote run
recorded four accepted jobs, one unused job and one local retry. The warm
remote run recorded five cache replays and zero remote attempts. These timings
are descriptive for this fixture and include work outside node placement.

Per-attempt attribution, comparable local execution measurements, bounded
profile invalidation and held-out physical evidence are prerequisites for an
opt-in recommendation. The existing per-build aggregates can combine failed
reservation attempts with a successful one, and their stage totals can overlap.
See [Learned placement investigation](DESIGN.md#learned-placement-investigation)
for the proposed measurements and safety constraints.

Acceptance: automatic placement improves representative total build times,
keeps small jobs local when appropriate, and handles stale/missing measurements
without starvation or unstable placement.

### Broader result sharing

Investigation-only slice: existing Windows sharing remains unchanged. The bounded
authenticated loopback probe now also copies identical sources to a different
registry home, requires local/farm misses and a new remote compilation, and
compares both library artifacts against an independent local run. The storage
identity probe asserts compiler-host sensitivity; removal of compiler-host hashing
from the implementation was not mutation-tested. Reproduce with
`cargo test -p crabfarm --locked --test cf28_cache stable_registry_results_cross_worktrees_and_restore_current_paths -- --exact --nocapture`.
See [Broader sharing investigation](DESIGN.md#broader-sharing-investigation-batch-5)
for exact source-role, compiler-content, trust, output-closure and invalidation
blockers. This is not acceptance of broader sharing or Unix equivalence.

Validate the existing stable-path policy independently on Linux/macOS first.
Then evaluate differing registry homes, workspace sources, generated inputs,
native dependencies and proc macros as separate extensions. Stable mappings must
apply consistently to local, remote, fallback and cache replay execution.

Acceptance: different worktree paths reuse eligible results that match an
independent local compiler run, with correct debug/source paths, diagnostic
rendering, Cargo freshness and input invalidation. Ambiguous mappings are refused;
never patch binary artifacts to conceal path differences.

### Input preparation and sandbox cost

Investigation-only slice: a bounded opt-in probe now separates collection,
hashing, owner-scoped have/need, encrypted-store population, authenticated reads,
fresh mapped writes and cleanup. It checks new-file discovery, same-size edits
to source/generated/dependency stand-ins, wrong owner/key rejection and sandbox
copy independence. Its hash invalidation assertion was mutation-tested by
temporarily ignoring mtime. Reproduce with
`cargo test -p crabfarm-node --locked --lib exec::tests::input_cost::bounded_input_preparation_and_materialization_probe -- --exact --ignored --nocapture`.
On one Windows debug-profile run (38 paths, 1.15 MB, seven unique blobs), hashing
fell from 6.542 ms to 2.347/2.292 ms and warm missing-blob storage was effectively
zero; authenticated reads remained 277–280 ms. This is synthetic local stage
evidence, not optimized compiler or network performance. No runtime behavior
changes. See [Input preparation investigation](DESIGN.md#input-preparation-and-sandbox-cost-investigation-batch-5)
for measured stages, probe limits and concrete release-profile, ownership,
invalidation and read-coverage prerequisites. Acceptance remains open.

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
