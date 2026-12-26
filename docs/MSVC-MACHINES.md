# Historical physical Windows executable-linking validation

> Preserved as a technical record only. Milestone 1 keeps final native linking
> on the host and does not claim physical mixed-release validation for retired
> Remote Build or linking workflows. The `msvc_linking` module, `msvc-profile`
> example, and `scripts/validate-msvc-machines.py` harness referenced below have
> been removed from the workspace.

Status: **gate pending**. A successful loopback test or a farm peer advertisement
does not establish independent installation equivalence. This procedure exercises
the existing admitted profile; it never expands admission, disables authentication,
normalizes executable bytes, or enables executable result caching. Run A→B and
then B→A before claiming symmetric physical-machine coverage. No speedup claim.

## Prerequisites and identity

Use two operator-attested separate physical Windows x64 machines (not two VMs,
worktrees, containers or nodes on one host), a private reachable network, PowerShell
7.4+, Python 3.11+, Git and the pinned Rust 1.100.0 x64 MSVC toolchain. Use the same
reviewed crabfarm commit on both. Record commit, OS build, physical asset IDs, VS
C++ tools version and Windows SDK version in a separate `operator-record.md`.
Do not record join codes, private keys, IPC tokens, environment dumps or job contents.

Keep normal repository checks/builds behind the configured crabfarm outer wrapper
and inner cache. Build outside the running release directory and use an explicit
isolated target, for example (in each machine's short-lived worktree):

```powershell
$target = 'D:/crabfarm-validation/build' # choose an existing local drive
cargo build -p crabfarm --bins --locked --target-dir $target
cargo build -p crabfarm-compiler --example msvc-profile --locked --target-dir $target
$compiler = Join-Path (& rustc --print sysroot) 'bin/rustc.exe'
& "$target/debug/examples/msvc-profile.exe" $compiler |
    Set-Content -Encoding utf8 'D:/crabfarm-validation/identity-A.json'
if ($LASTEXITCODE) { throw 'Profile discovery failed' }
```

Run the same commands on B and save `identity-B.json`. The example calls production
`msvc_linking::discover`: it hashes ordered compiler/sysroot/linker/native roots,
including MSVC and SDK import libraries. JSON records the complete BLAKE3 profile,
compiler/linker hashes, target, and ordered locally resolved SDK/MSVC search paths.
Archive the selected installations' version labels beside it. Version labels alone
are insufficient; all three hashes must match. Installation paths may differ.
The profile rejects inherited LINK, _LINK_, LIB, LIBPATH and RUSTC_BOOTSTRAP;
use a normal shell, not a VS developer shell. Fix installation mismatches rather
than editing JSON or weakening discovery. Transfer the public identity JSONs via
an approved authenticated channel and verify their hashes out of band. Recompute
the worker's identity immediately before and after the run to detect installation
changes. The harness independently rechecks the submitter's production profile
before and after each invocation.

## Isolated authenticated farm

Choose new, empty, machine-local homes outside the repository. Never reuse the
sign-in farm's home. Set `CRABFARM_HOME` only in the validation shells on each
machine; no services, autostart or persistent environment changes. Each node's
`config.toml` should contain the following with its own IP and the other IP:

```toml
node_name = "physical-A" # physical-B on B
listen = "192.168.50.10:19443" # actual A/B address, private interface only
peers = ["192.168.50.11:19443"]
mdns = false
slots = 1
local_slots = 1
auto_install = false
prefer_remote = true
remote_linking = true
cache = false
cache_worktrees = false
```

Explicitly allow only the required private-network peer port under the operator's
firewall policy; this procedure does not modify firewall rules. In A's shell:

```powershell
$env:CRABFARM_HOME = 'D:/crabfarm-validation/home-A'
& "$target/debug/crabfarm.exe" farm create --name physical-A
& "$target/debug/crabfarm.exe" node
```

Keep `node` in its foreground shell. In a second A shell with the same process-only
home, run `farm invite --addr 192.168.50.10:19443`. Privately convey that one-use,
ten-minute code to B; do not include it in retained evidence or shell transcripts.
On B, with its own process-only home, run `farm join <code> --name physical-B`,
then `node` in a foreground shell. Use actual reachable addresses. Bound each
setup CLI to 60 seconds; cancel if it exceeds the deadline and resolve the cause.
Only stop the foreground nodes created for this run (Ctrl+C); never stop by name.
Use an operator timer to stop each validation node after at most 30 minutes.

Review `status` on both ends within 90 seconds: exactly one online peer, the
expected node IDs/hosts, cache off and no unrelated jobs. Membership uses the
throwaway farm CA, mutually authenticated TLS 1.3, and normal authenticated local
IPC. Record the public CA certificate SHA-256 on both machines and confirm equality;
retain public node IDs/certificate fingerprints, never private material. An online
peer must be the independently identified physical machine. A transport failure
is a failed validation; never add plaintext/insecure transport. Record both nodes'
status before/after each phase, worker executed-job/activity evidence for
`link_fixture` and test compilation, and the bounded, redacted refusal reason
for the fallback phase. The harness retains submitter counters; this worker-side
review ties them to the intended physical machine.

## Bounded harness on the submitter

Use absolute paths. Start with a new `root` outside any checkout and keep the same
canonical path for every phase. Keep the evidence tree and every validation home
disjoint in both directions. The harness checks the submitter home against the
evidence root using resolved paths and filesystem identity, checks the evidence
tree for reparse points, and rejects ancestor Cargo config files. Use fresh,
operator-controlled directories throughout the run.
The baseline home must be a *different*, fresh home with no running node and with
`remote_linking = true`, `cache = false`, `cache_worktrees = false` in config.toml.
The harness requires `--profile-probe` from the reviewed build, pins `RUSTC` to
the exact profiled compiler, invokes the real `cargo.exe` beside it, and supplies
an isolated Cargo home and explicit linker flags. It clears inherited build and
wrapper overrides for the public fixture. Repository checks continue to self-host.
Start a new baseline when migrating older evidence to this harness.

```powershell
$common = @('--root', 'D:/crabfarm-validation/run-A',
    '--identity', 'D:/crabfarm-validation/identity-A.json',
    '--peer-identity', 'D:/crabfarm-validation/identity-B.json',
    '--machine', 'asset-A', '--peer-machine', 'asset-B',
    '--profile-probe', "$target/debug/examples/msvc-profile.exe",
    '--crabfarm', "$target/debug/crabfarm.exe")
python -B scripts/validate-msvc-machines.py baseline @common --home D:/crabfarm-validation/baseline-home
if ($LASTEXITCODE) { throw 'Baseline failed' }
python -B scripts/validate-msvc-machines.py remote @common --home D:/crabfarm-validation/home-A
if ($LASTEXITCODE) { throw 'Remote evidence collection failed' }
```

The offline fixture has a leaf→middle→binary/test Rust dependency chain, an
existing-profile kernel32 import, a warning, a `file!()` assertion and a locally
executed returned binary/test. Each Cargo child has a 300-second limit; execution
has 20 seconds and status 30 seconds. Timeout terminates only its recorded child
tree. Four phases check cold build (3 remote successes), test (1 new success),
fresh test (0), and clean rebuild (3). Every executable and dep-info SHA-256 and
the complete structured compiler diagnostics must match the independent baseline.
Both runs use the same paths, so no dep-info or binary normalization is allowed.
Unexpected PDBs fail. Retained targets permit inspection of any other outputs.
Source/manifests/lockfile input hashes, compiler identity, CLI hash, stdout/stderr,
counter deltas and per-phase artifact hashes remain under the evidence root.
On failure, inspect evidence and use a new root for a full rerun. Caching remains
off for the Cargo freshness phase.

For the negative control, stop **only B's validation node**, set its isolated
`remote_linking = false`, restart it and wait at most 90 seconds for reconnection.
Do not change A's opt-in. Then on A:

```powershell
python -B scripts/validate-msvc-machines.py fallback @common --home D:/crabfarm-validation/home-A
if ($LASTEXITCODE) { throw 'Fallback evidence collection failed' }
```

The fallback build must delegate the two libraries, count one remote failure and
reproduce the baseline executable, dep-info, and diagnostics locally. Restore only
B's validation config before reversing roles. Use a new baseline home/root and
swap identities, assets, and homes for B→A.

## Required operator sign-off

Successful harness invocations write `physical_gate: pending_operator_review`.
The physical gate requires a dated operator sign-off on the evidence manifest
for **each direction**. Record the operator and hash the retained public evidence
files, including the baseline, remote and fallback summaries. The sign-off must
reference evidence for all of the following.

1. Map each physical asset and independently generated profile JSON hash to the
   node ID and public certificate fingerprint observed in the isolated TLS farm.
   Include the matching public CA hash and reciprocal peer observations. Asset
   labels or node display names alone cannot establish that mapping.
2. Correlate each cold build, test compile and clean rebuild with the expected
   authenticated worker's fixture activity. Match job identifiers when available,
   or document the bounded phase windows, crate names, and isolated single-job
   setup used to correlate the records. Confirm no work for the fresh phase and
   no unrelated traffic throughout.
3. Correlate the failed `link_fixture` executable job with the expected worker's
   **`executable linking disabled`** refusal and with the local rerun that produced
   the matching artifact. Collect bounded, redacted submitter and worker evidence
   from the isolated nodes. A generic remote error, a timeout, or aggregate
   `(2, 1)` counters leave the gate pending. If the available diagnostics cannot
   tie the refusal to the fixture and worker, leave the gate pending.

Keep secrets in the isolated homes, outside the shared evidence. Cleanup is an
operator step after both foreground nodes stop. The harness retains homes and evidence.

## Current environment blocker

During harness development, the local existing farm reported `acer-nitro-5` and
one online Windows peer, `legion-5-pro`; the macOS peer was offline. This is
reachability evidence only. The session exposes local shell/file tools and no
remote command connector or established remote-management endpoint/credentials.
It cannot obtain B's independently resolved profile/SDK inventory, create/start
an isolated B validation home, toggle only that home's opt-in, or collect worker
evidence. The existing shared farm also has cache enabled and unrelated history;
its settings/services were left untouched. No independent-machine gate was run
or claimed. An operator with access to both physical machines must execute the
steps above; operator-attested asset IDs alone do not prove physical separation.

Local harness control: the four baseline phases passed using the installed CLI,
Rust 1.100.0, VS Build Tools MSVC 14.44.35207 and SDK 10.0.20348.0. The discovered
production profile was
`39ed098a59fff2b956a8d42ac6894684ae03bfe6e1724ccee89b19ed4dc6aab2`.
The control supplied the same local identity as both JSON inputs and synthetic
asset labels, solely to exercise baseline collection; it is not a second-host
claim. Local evidence is retained at
`C:/Users/admib/AppData/Local/Temp/opencode/msvc-physical-validation/local-control-final/baseline`.
