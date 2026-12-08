# Field notes: crabfarm driving a large workspace (claude-code-mux)

This is a record of one real deployment, kept because several of its findings are
not obvious from `DESIGN.md` alone. It is not a specification: where this file and
`DESIGN.md` disagree, `DESIGN.md` is right and this file is stale.

The workload is `claude-code-mux` (ccm), a 44-member Cargo workspace of 435
packages pinned to Rust 1.93.1, built from a Windows notebook that hands the
work to a second, faster notebook over Tailscale.

## 1. The farm

| | `acer-nitro-5` | `legion-5-pro` |
|---|---|---|
| Role | submitter | worker, and farm CA |
| CPUs | 16 logical / 8 physical | 16-core Ryzen 9 7945HX |
| `slots` (served to peers) | 4 | 14 |
| `local_slots` | 6 | 4 |
| `accept_remote_jobs` | `false` | `true` |
| Rust toolchains | 1.93.1, 1.95.0, 1.100.0 | 1.93.1, 1.100.0 |
| Data directory | `O:\CodingCache\crabfarm` | `%CRABFARM_HOME%` on the Legion |

The farm is deliberately one-directional: the Legion builds, the Acer submits.
The Acer accepts no inbound connections at all, so no firewall rule exists on it
and no inbound port is needed at all: the worker dials back (CF-34). A relayed
link is correct but slow, see `FIELD-NOTES-NETWORK.md`. `slots = 14` on a 16-core
part leaves two physical cores for the owner; `local_slots = 4` still fits inside it.

`peers` uses the MagicDNS name, not an IP, so a tailnet address change does not
strand the farm:

```toml
peers = ["legion-5-pro:47070"]
listen = "<acer-tailnet-ip>:47070"     # tailnet address only, never 0.0.0.0
mdns = false                            # unusable across a tailnet
```

**The Legion must hold the CA.** Only the CA holder can `farm invite`, and
`farm::join` refuses when `ca.crt` already exists. An accidental `farm create` on
the Acer was undone with `farm leave --yes`, which parks the identity under
`left-farms\<timestamp>\` rather than deleting it.

**The worker needs no checkout of the project.** `DESIGN.md` section 9 materialises
the job sandbox on the peer, so nothing has to be kept in sync, and a checkout on
the Legion would be a liability rather than a help. The "same path on both
machines" note in `DESIGN.md` (Known gaps 4) is about the *submitter's* build
location for compile-cache keys, not about the worker.

## 2. Getting every ccm build onto the farm

The requirement was that ordinary `cargo build`, `cargo test`, `cargo nextest run`
and the `cargo build` inside `_dev.ps1` use the farm, in the main checkout and in
all 24 worktrees, with no command prefix.

`crabfarm enable` cannot do that here, for two independent reasons:

1. **The config file is tracked.** ccm tracks `.cargo\config.toml`, so `enable`
   would either refuse or dirty the tree in every worktree.
2. **`crabfarm enable --global` cannot work for this project at all.** `guard.rs`
   accepts `-C linker=` only as a bare program name or a mapped path. ccm's
   tracked config names the *relative* `.cargo/rust-lld.cmd`, which is neither, so
   a peer refuses the job:

   ```
   -C linker is not a bare name or a mapped path
   ```

   The refusal cascades: the refused rlib drags `unicode_ident` -> `proc_macro2`
   -> `quote` -> `syn` back to local compiles. A single global value cannot fix it
   either, because the linker has to be resolved per project from that project's
   own toolchain pin (ccm pins 1.93.1, crabfarm pins 1.100.0).

### The mechanism

`O:\CodingCache\crabfarm-shell\ccm-farm.ps1`, dot-sourced from the PowerShell
profile, installs a `prompt` hook. When `$PWD` is inside the ccm workspace it sets
the same variables `farm-shell.ps1` sets, and when you leave it restores whatever
was there before:

| Variable | Value |
|---|---|
| `CRABFARM_HOME` | `O:\CodingCache\crabfarm` |
| `RUSTC_WRAPPER` | `crabfarm.exe` (the farm wrapper) |
| `CRABFARM_INNER_WRAPPER` | `kache.exe` (local runs only) |
| `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER` | absolute `rust-lld.exe` of the pinned toolchain |

Workspace detection covers `<main>\*` (which includes `.dev\worktree\*`) plus any
worktree anywhere whose `.git` *file* points into `<main>/.git/worktrees/` — the
C:\ worktrees under `.devspace` are found that way.

Because `RUSTC_WRAPPER` is an environment variable, cargo uses it for every
invocation in that shell. Nothing is written to the user or machine environment
and no project file is touched, so `git status` stays clean in every worktree.

### Backwards compatibility

crabfarm is a *preference*, never a requirement. If `crabfarm.exe` is missing the
script changes nothing at all, and plain `cargo` keeps using the tracked
`.cargo\config.toml` and its relative `.cmd` — exactly the build that worked
before. Kache and the linker are individually optional. Anything the variables
held before activation (an `sccache` wrapper, a hand-set linker) is snapshotted on
entry and restored on exit.

Verified: absent crabfarm -> no variable touched and no PATH change; present
crabfarm but absent Kache -> farm on, no inner wrapper; a pre-set
`RUSTC_WRAPPER=C:\pre\sccache.exe` came back intact after leaving the tree.
Tested on PowerShell 7.6 and Windows PowerShell 5.1.

One bug worth remembering, found only by running it in a real session rather than
by dot-sourcing in a test: the profile's own temp variable `$ccmFarm` collided
case-insensitively with the script's `$global:CcmFarm` state, and the cleanup line
`Remove-Variable ccmFarm` wiped the state. PowerShell variable names are
case-insensitive; prefix temp variables.

## 3. Autostart, and the `CRABFARM_HOME` trap

The executable path below is historical. The current local release destination
is `O:\CodingRepos\crabfarm\release\` (see
[RELEASING.md](RELEASING.md#local-release-builds-on-the-owner-windows-pc)). Moving
build output does not update an existing autostart entry; that requires an
explicit owner-run service command.

`crabfarm service install` writes a bare `HKCU\...\Run` value:

```
"O:\CodingCache\cargo-target\crabfarm\release\crabfarmd.exe"
```

`crabfarmd` reads its data directory *solely* from `CRABFARM_HOME`
(`config::data_dir`), falling back to `%APPDATA%\tanynguyen97\crabfarm\data`. Using the
custom data directory `O:\CodingCache\crabfarm` without persisting that variable
therefore starts a **second, empty node** in `%APPDATA%` on every sign-in, not the
farm. This was confirmed the hard way: launching the bare Run command with no
variable set created `node.lock` and `logs\node.log` under `%APPDATA%`.

The fix is to persist the variable once, for the user:

```powershell
[Environment]::SetEnvironmentVariable('CRABFARM_HOME','O:\CodingCache\crabfarm','User')
crabfarm service install
```

The run key stays a bare path, which `service status`/`uninstall` recognise, and
the child inherits the variable from the user environment block at sign-in. This
also makes `crabfarm` resolve the right data directory in every project, not just
ccm.

Two consequences to keep in mind:

- The node starts at **sign-in**, not at boot.
- The autostart process is `crabfarmd.exe`, which is
  `windows_subsystem = "windows"`. A failed start writes nothing to a console;
  the place to look is `logs\node.err`, not a terminal.

## 4. What it actually measured

Fresh target directories, so there was real work to distribute. Counters are per
node start; the baselines below are deltas.

| Run | Remote ok | Remote failed | Local | Wall |
|---|---|---|---|---|
| `crabfarm cargo build` (435 packages) | 122 | 14 | 154 | 5m38s |
| `crabfarm cargo test --no-run --profile dev-run` | 153 | 0 | 173 | 5m32s |
| `crabfarm cargo nextest run -p ccm-compression` | 63 | 0 | 35 | 90.7s |
| plain `cargo build -p ccm-compression`, main checkout | 36 | 0 | -- | 109.5s |
| plain `cargo check`, C:\ worktree | 43 | 0 | -- | 129.7s |
| plain `cargo check -p ccm-protocols`, cold dir, after node restart | 44 | 0 | 42 | 58.9s |

All 15 test harnesses linked. Test *harness* crates link locally by design
(`DESIGN.md` section 5 excludes `--test` builds from remote eligibility), but every
dependency rlib behind them crosses the wire, so `cargo test` gets the same
benefit as `cargo build`.

The compile cache works as documented: `cargo clean -p ccm-compression` then a
rebuild was a local hit, replays in 0.66s and reports
`1 hits (1 local, 0 farm), 2.7 MiB of rustc output reused`.

## 5. What stays local on this workspace

These are the honest limits of the current build, measured on ccm.

- **`include_str!` outside the package directory.**
  `ccm-provider-management` reads `include_str!("../../../assets/provider_presets.json")`.
  Input collection (`src/inputs.rs`) walks only `CARGO_MANIFEST_DIR`, so the file
  is never shipped and rustc on the peer fails with
  `couldn't read ...assets\provider_presets.json (os error 3)`. The dep-info names
  the file, but that is only known after compiling. ccm's own rules require that
  asset to live at the workspace root, so this is a crabfarm gap to close.
- **A crate that bakes `CARGO_MANIFEST_DIR` into its output.**
  `crates/ccm-admin-http/src/assets.rs` uses `env!("CARGO_MANIFEST_DIR")`, so the
  peer's sandbox path lands in the rlib. The submitter's output scan catches it,
  discards the staged files and reruns locally (`SandboxPathInOutput`). This is
  correct and unfixable: a compiled-in absolute path cannot survive relocation.
- **Three crates just over the input cap.**
  `ccm_server_services` (259 MiB), `ccm_server_admin` (256-257 MiB) and
  `ccm_pricing_advisor` (256 MiB) exceed `inputs::MAX_TOTAL`, a hardcoded 256 MiB
  constant rather than a config field, and miss by 0-3 MiB. Making it configurable
  is the cheapest real win available.
- **A single peer disconnect costs one fallback wave.** At 03:41:09 UTC one
  control-link drop on the Legion lost 14 in-flight jobs to
  `RemoteFailed`/`remote job failed: connection to the peer lost`; the link
  reconnected three seconds later. crabfarm reruns those locally rather than
  retrying remotely, which is safe but leaves the peer's 14 slots idle during the
  rerun. Worth investigating on the worker side (`logs\node.log`).

`LocalSlotFree` is not a defect. With 14 Legion slots already saturated the
scheduler correctly prefers local; `prefer_remote = true` would not change it,
because that setting still requires a peer with a free slot.

## 6. Operating it

```powershell
# new window, or dot-source once
. O:\CodingCache\crabfarm-shell\ccm-farm.ps1

# then plain cargo, in the main checkout or any worktree
cargo build --profile dev-run
cargo nextest run --cargo-profile dev-run

# state
crabfarm status            # peers, jobs, local-because breakdown, cache line
crabfarm doctor            # toolchain/compat problems, wrapper config, stale artifacts
crabfarm service status    # autostart on/off and node running
```

The explicit launcher still exists for scripts and for building a project that
should not be auto-routed:

```powershell
. O:\CodingCache\crabfarm-shell\farm-shell.ps1 O:\CodingRepos\crabfarm
crabfarm cargo build --release
```

Counter hygiene: `crabfarm status` counters reset when the node restarts. After a
restart, a build that shows `0 remote` may simply be a compile-cache hit, not a
regression; check the `compile cache:` line before concluding anything.

## 7. Reads worth knowing

- A relative `-C linker` value (.cmd shim) is refused by peers and cascades into
  dependent crates. Use an absolute path, which also fixes Kache marking every
  proc-macro crate uncacheable.
- The executor spawns the peer's rustc directly with `env_clear()` and filters
  `RUSTC*`, so a `RUSTC_WRAPPER` (Kache, sccache) on the worker is never reached.
  Kache therefore only helps the machine that actually compiles locally.
- `scheduler::eligible()` refuses to send a job unless the peer already advertises
  a matching toolchain, so `auto_install = true` cannot bootstrap a version the
  worker has never seen. Symptom: a silent `NoPeer` with a healthy-looking peer in
  `status`. Install the pinned toolchain on the worker and restart its node.
