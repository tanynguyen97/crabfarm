# Getting started

Build Rust projects on your notebook with the cores of your desktop. This guide
uses the desktop companion to create a farm, connect your machines and route
ordinary Cargo builds. CLI commands are provided as a reference for headless
machines and advanced maintenance.

You need two or more machines you own and trust, on the same network (or a VPN),
with Rust installed on each (`rustup`). Distributed builds currently require
Windows machines with matching compilers. Installation and setup are per user;
allowing inbound connections through Windows Firewall requires administrator
rights (step 4).

## 1. Install on the desktop

1. Download `crabfarm-<version>-setup.exe` from the [Releases page](https://github.com/tanynguyen97/crabfarm/releases) (or use the file you were given).
2. Run it. Windows SmartScreen may say "unknown publisher" because the file is not code-signed: choose **More info**, then **Run anyway**.
3. Choose the optional setup settings you want:
   - **Add crabfarm to PATH** lets you type `crabfarm` in any new terminal.
   - **Start the crabfarm node when I sign in** keeps the node running in the background (no window).
4. Build and launch the desktop companion using the
   [companion instructions](../ui/README.md#run). Release archives and the
   Windows installer do not yet include it. Keep `crabfarm-ui` beside matching
   `crabfarm` and `crabfarmd` binaries so its node and routing controls work.

If you cannot build the companion, use the [CLI reference](#cli-reference)
instead. You do not need to repeat CLI setup after configuring through the UI.

## 2. Create the farm (desktop, once)

1. Launch `crabfarm-ui` and select **Create / join farm…** in the sidebar.
2. Enter a machine name, such as `desktop`, and leave the join code empty.
   Complete setup to create the farm.
3. Select **Start node** in the sidebar if the node is stopped. UI setup does
   not start it or change startup at sign-in.
4. Open **Machines** and select **Invite machines**. Enter the desktop's
   reachable address and port, for example `192.168.1.20:47070`.
5. Select **Create single-use code**, then **Copy code**. The invitation expires
   after 10 minutes and can be used once. Only share it with a machine you own
   and trust.

For a VPN, use an address the notebook can reach over that VPN (step 5). The
desktop's node must be running when the notebook joins.

## 3. Install on the notebook and join

Install the same version and build the companion on the notebook. Follow your
employer's policies before installing software or sharing work code (step 7).

1. Launch the companion and select **Create / join farm…**.
2. Enter a name, such as `notebook`, and paste the desktop's invitation code.
   Do not leave it empty: that would create a separate farm.
3. Complete setup, then select **Start node** in the sidebar.
4. Open **Machines** to confirm the desktop is connected and inspect its free
   capacity.

If the notebook already belongs to another farm, stop its node using
**Stop/Restart node → Stop**, then select **Join another farm…** on **Machines**.
Enter an invitation from the destination farm and confirm **Leave and join**.
The old identity is backed up under `left-farms` in the data folder. Leaving a
farm's creator removes its ability to issue invitations for that old farm.
Start the node again after joining; startup settings are unchanged.

## 4. The Windows Firewall question

The first time the node listens on the network, Windows asks whether to allow `crabfarmd`. Tick **Private networks** only and allow it. Do this on the desktop (it is the machine that works for the others). Answering the prompt needs **administrator rights**: on a managed notebook where you are a standard user you cannot.

If the prompt never appeared, or you are on a Public network profile, an administrator can add the rule once (admin PowerShell):

```powershell
netsh advfirewall firewall add rule name="crabfarm" dir=in action=allow program="$env:LOCALAPPDATA\Programs\crabfarm\crabfarmd.exe" protocol=TCP localport=47070 profile=private
```

Use the actual path of the `crabfarmd.exe` beside your companion if you built it
separately, and adjust the port if your `listen` setting differs.

A notebook that only SENDS work needs no firewall rule: it connects outward to the desktop (every job connection and the control connection are opened by the machine that wants the work done, and the nodes dial each other, so one direction is enough). On such a notebook, put this in its `config.toml` (step 5 shows where) so it never accepts jobs from others:

```toml
accept_remote_jobs = false
```

If you also want to avoid the prompt entirely, let the notebook listen on the loopback address only (`listen = "127.0.0.1:47070"`); nothing then listens on the network. The notebook must still reach the desktop: add it under `peers` (step 5), because discovery on the local network may be blocked by the notebook's firewall too. (Checked in the code: job and control connections to a peer are opened outbound by the submitting node; not tried on a managed Windows notebook.)

## 5. VPN, Tailscale or another network

Machines find each other automatically on the same local network. Across a VPN (or Tailscale), tell each node where the others are. Open `%APPDATA%\tanynguyen97\crabfarm\data\config.toml` (create it if it does not exist) and add:

```toml
peers = ["desktop.my-tailnet.ts.net:47070"]
```

Use the other machine's VPN name or IP. When creating the invitation in
**Machines → Invite machines**, enter that address under **Reachable host:port**,
for example `desktop.my-tailnet.ts.net:47070`.

The path between the machines decides how fast the farm is. `tailscale ping <peer>` says `via <ip>:41641` for a direct path and `via DERP(...)` when Tailscale relays every byte; a relayed link is still correct, but it caps how fast a peer can return compiled crates. If one machine is behind carrier-grade NAT (`netcheck` shows a `100.64.0.0/10` address, or `MappingVariesByDestIP: true`) and neither has IPv6, there is no direct path: enabling IPv6 on both routers fixes it without any change to crabfarm. `docs/FIELD-NOTES-NETWORK.md` has a one-minute checklist and one measured before/after.

After editing `config.toml`, select **Stop/Restart node → Restart** in the
companion's sidebar. This restarts the node without changing startup at sign-in.
Configure optional startup separately in **Settings → Startup**.

## 6. Use it in a project

### Recommended: set up Cargo routing in the companion

On the machine where you run Cargo:

1. Open **Settings → Cargo routing** and select a trusted Git repository.
2. Select **Set up & repair**. Review the proposed PATH changes before
   confirming; this installs missing routing, enables the repository and its
   worktrees, and applies supported node/connection fixes.
3. Restart the companion and open a new terminal after PATH setup.
4. Build from the repository using ordinary Cargo commands:

```powershell
cargo build --release
cargo test
```

Routing covers `build`, `check`, `test`, `clippy` and their built-in short forms
only in enabled repositories. Current and future linked worktrees share the
setting; another clone does not. No project files change. Test execution,
linking and safety-ineligible compilation remain local. A release build is a
good first check because incremental workspace compilation normally stays local.

On macOS/Linux, routing installation prints a shell PATH line to add yourself;
it does not edit shell profiles. Shell aliases/functions and IDEs using an
absolute Cargo path can bypass routing. Check the terminal your editor or agent
actually uses with `crabfarm route status` when troubleshooting.

Use **Check only** for read-only setup checks. Enable or disable the selected
repository in the **Repository** section; enabled registration stays visible in
green. Dispatcher install/remove actions are in **Cargo dispatcher** above Repository. The alternative wrapper
commands and Cargo configuration options are in the [CLI reference](#cli-reference).

**Remote Build** is retired. A repository saved with that route is refused before
Cargo starts and is never silently retried locally. Refresh an older PATH
dispatcher first, then preview and explicitly confirm migration:

```powershell
crabfarm route install
crabfarm route migrate
crabfarm route migrate --yes
```

Confirmation replaces the saved route with wrapper routing for the repository's
current and future linked worktrees. It does not edit project files or start a
build. `crabfarm route uninstall` refuses while any legacy route remains. Use
`CRABFARM_ROUTE=off` only as an explicit per-process routing bypass. The former
Remote Build design and validation records remain available in
[REMOTE-BUILD-HISTORY.md](REMOTE-BUILD-HISTORY.md), [REMOTE-BUILD.md](REMOTE-BUILD.md),
and [MSVC-MACHINES.md](MSVC-MACHINES.md).

## 7. Work repositories

crabfarm sends your project's source code to your own machines to compile it there. The traffic is encrypted and only machines in your farm can connect, but be clear about what that means:

- A peer sees the plaintext source it compiles, and the code of proc macros runs on it, so every machine in the farm must be one you control. Do not join a machine you do not trust.
- If your employer restricts where code may be copied, check that a second company machine is allowed. A private desktop at home is not.

Two settings in `config.toml` (same file as above, on the machine you build from) limit what leaves the machine:

```toml
# Never sent to a peer: these projects always compile locally.
local_only = ['C:\Work\secret-project', 'C:\Work\customer-x']

# Sent, but peers delete it right after each job instead of keeping a cache.
sensitive = ['C:\Work']
```

- `local_only` is the strong one: crates whose source or manifest lies under one of those folders are never sent. Their dependencies from crates.io may still be, because they are public; dependencies you keep under the folder are covered.
- `sensitive` is weaker: the peer still reads the source while compiling; it just does not keep it afterwards. Nothing under `sensitive` or `local_only` enters the compile cache (step 8) either.
- For a work notebook the safe setup is: `local_only = ['C:\Work']` on the notebook. It can still serve builds for the desktop, which is the useful direction. Then the notebook stays a plain helper and none of the work code travels.

Restart the node after changing the file using **Stop/Restart node → Restart**.

## 8. Check that it works

Keep the companion open while building. **Overview** shows readiness, available
remote capacity and a live activity chart. **Activity** shows individual jobs,
including local fallback reasons. **Machines** shows connection health and
capacity; **Test this → remote** runs a tiny actual remote Rust compile to check
the connection without building a project.

Some work is expected to remain local: native linking (including the final test
harness link), build scripts and incremental workspace compilation. Eligible
library and metadata-only compiler steps may still use the farm. The proc-macro
crate itself always compiles on the checkout host. Consumer crates may use the
farm only when their eligibility and active policy permit it; Strict keeps consumers
with a proc-macro dependency local. Ordinary libraries without that dependency
remain eligible under the normal rules.
Remote failures trigger a local retry rather than using an uncertain result. Repeated failures or missing peers warrant setup checks
(step 9).

### See where a build spends time

Routed Cargo builds print an aggregate report automatically. It includes Cargo
wall time, measured stages, cache hits and local fallback reasons. Saved reports
live in `<home>/build-reports/history.json`; history is bounded to seven days,
1,000 reports and 1 MiB. Set the process environment variable
`CRABFARM_BUILD_REPORT=0` to disable printing and saving for an invocation.

Node totals may include concurrent builds, and stage timings can overlap. Compare
wall times from separate builds rather than adding stage totals.

### The compile cache

Open **Settings → Cache** to inspect and manage cached results. Eligible library
compiles are kept by default (up to 10 GB), so an identical compiler, target,
arguments, sources and dependencies can reuse a result without running rustc.
Reuse across machines also requires matching project paths. Local results from
crates using proc macros are never stored; eligible remote results can be cached.

In **Settings → Builds → Proc-macro inputs**, choose **Sandbox** or **Strict**.
Strict keeps crates using proc macros local and skips crabfarm result reuse for
them. Choose it when macros may read files outside tracked inputs. The change
applies to new jobs without restarting the node.

For configuration details and cache limitations, see
[DESIGN section 16](DESIGN.md#16-compile-cache-cf-28).

## 9. If something is wrong

Start in **Settings → Cargo routing**. Select the affected repository and use
**Check only** for a read-only diagnosis, or **Set up & repair** to apply
supported setup fixes after confirmation. **Run maintenance** checks and repairs
supported node/connection issues without enabling a new repository. Findings
and repair hints appear under **Show details**.

Check **Machines** for offline peers and use its directional compile tests to
verify connectivity. If the node is stopped, select **Start node** in the
sidebar. CLI diagnostics below are available for deeper troubleshooting and
exporting a diagnostic bundle.

### CLI diagnostics reference

```powershell
crabfarm doctor        # read-only checks for this machine and project
crabfarm doctor --fix  # apply supported safe repairs
crabfarm doctor --dump --out file.txt # export a secret-free diagnostic bundle
```

Run Doctor inside the affected project to include project checks.

- **`UnknownDependency`**: check `crabfarm status` for missing records versus changed files, and `node.log` for the dependency path. If another build rewrote the outputs, run the same build with a fresh directory, for example `crabfarm cargo build --target-dir target-crabfarm`. Keep your original profile and features, reuse that directory for Crabfarm builds, and keep bypass builds separate. No global clean is needed.
- **Everything runs locally (`NoPeer`)**: check that both nodes are running, the firewall (step 4) and the peer addresses (step 5).
- **`dial-back`**: the peer opens job connections in the reachable direction; this is normal. `FAILING` means neither direction works.
- **First build is slow**: a worker may need to install the project's Rust toolchain via `rustup`.
- **Version mismatch**: protocol 20 nodes can work with peer protocols 12–19 for ordinary jobs; features requiring a newer execution contract fall back locally. An error like `peer speaks protocol 11, this node speaks 20` means the peer is outside the supported range. Update that machine and restart its node. Local wrappers and their node need matching behavior; retired Remote Build endpoints are not a current workflow.
- **`link.exe` not found on macOS**: the final Windows-target link runs on the Mac that submitted the build. Follow the [cargo-xwin setup](MACOS.md#link-windows-msvc-output-on-apple-silicon), including both Homebrew `llvm` and `lld`, or submit the build on Windows.
- **The log**: `%APPDATA%\tanynguyen97\crabfarm\data\logs\node.log` records crate names, sizes and timings, never job contents or environment values.

Stop or restart a node with **Stop/Restart node** in the sidebar. This does not
change startup at sign-in.

## 10. Update

Updating installed releases currently uses the CLI:

```powershell
crabfarm update          # download the newest release from GitHub and install it
crabfarm update --check  # only say whether there is a newer one
```

It runs the new setup silently and keeps your choices (PATH entry, autostart); a node that was running is running again afterwards. The download comes only from this project's GitHub releases over HTTPS and is checked against the release's `SHA256SUMS.txt` before it runs. `--pre` takes release candidates too. Update every machine of the farm: machines with different protocol versions cannot work together.

Release updates do not include the separately built companion. Rebuild it from
the matching source version and keep its backend binaries together.

### Try a Mac as a worker for a Windows build

This trial starts the build on Windows and uses the Mac for eligible compilation.
For builds started on the Mac, see [macOS nodes and Windows-target builds](MACOS.md)
for check/clippy commands, local MSVC linking with cargo-xwin and execution limits.

Start with an x86-64 Windows MSVC submitter and a Mac worker. Install the
same Crabfarm revision and protocol on both machines, then join the Mac to the
Windows farm using an invitation. On Windows, use `rustc -vV` from the project directory to
find the Rust release, commit hash and host. Then on the Mac, install the
corresponding version and add the Windows target to it (using `1.100.0` as an
example):

```sh
rustup toolchain install 1.100.0 --profile minimal
rustup target add --toolchain 1.100.0 x86_64-pc-windows-msvc
rustc +1.100.0 -vV
```

Compare the release and commit hash with Windows. Restart the Mac node after
installing the target (`crabfarm node --stop`, then `crabfarm node` in a
terminal). `crabfarm status` should show the Mac online; `crabfarm doctor --dump`
shows the advertised compiler and installed targets. In a companion build
with mixed-host diagnostics, **Machines → Test this → remote** on Windows runs
a real metadata compile on the Mac. Only the destination needs the extra
target. The reverse direction would require the Mac's host target on Windows.

For a smoke test, use a fresh small binary project with an ordinary
`src/lib.rs`. Put `pub fn answer() -> u32 { 42 }` there and call it from
`src/main.rs` using the library's crate name. Keep the trial free of proc macros
and native dependencies. Set these in the Windows node's `config.toml` and
restart it before the trial:

```toml
build_mode = "prefer_remote"
cache = false
cache_worktrees = false
```

This prefers an eligible remote worker and ensures a cache hit cannot stand in
for remote work. On a farm with multiple workers, inspect the job destination in
Activity; another Windows worker may be selected instead of the Mac. Run
`crabfarm cargo build --release` on Windows and check that `remote ok` on Windows
and `jobs served for peers` on the Mac increase. Then
run the resulting executable on Windows, where the linker and SDK stay. Build
scripts, final linking, proc macros, and crates that use them stay on Windows.
Crates with explicit rustc path remaps or Rust `include!` also stay on the
source host when the peer uses another path style. If a library runs locally,
check the fallback reason in `crabfarm status`.

For the reverse trial, install `aarch64-apple-darwin` (Apple Silicon) or
`x86_64-apple-darwin` (Intel) on the Windows worker under the same Rust release,
then run the build on the Mac. The Mac still needs the local Apple linker and
SDK (Xcode Command Line Tools); use the same `MACOSX_DEPLOYMENT_TARGET` for
local comparisons. Only the worker needs the additional rustup target.

The [2026-12-07 trial](FIELD-NOTES-MACOS.md) passed directed Windows-to-Mac
metadata compilation. Full live library/link/freshness acceptance remains open.
The old test artifacts used protocol 10; they cannot communicate with the newer
protocol in current `main`. Rebuild all participating nodes and wrappers together.

## 11. Uninstall

Before removing Crabfarm, remove its Cargo routing through **Settings → Cargo
routing → Cargo dispatcher**, or run `crabfarm route uninstall`. Quit the
companion before removing its binaries.

In Windows Settings, open **Apps → crabfarm → Uninstall** (or run `uninstall.exe`
in `%LOCALAPPDATA%\Programs\crabfarm`). It stops the node, disables startup and
removes crabfarm from PATH. Farm identity and cache remain unless you select
**Also delete my farm identity and cache**; keeping them lets a reinstall rejoin
the same farm. Separately built companion binaries are not removed by the
installer.

If you used the CLI wrapper configuration below, run `crabfarm disable` in each
configured project before uninstalling. The uninstaller removes a global
wrapper entry pointing at its install, but cannot find project-local entries.

## CLI reference

### Headless farm setup

Use these commands instead of UI setup, not in addition to it:

```powershell
# First machine, once:
crabfarm farm create --name desktop
crabfarm farm invite --addr 192.168.1.20:47070

# Second machine, once: paste the complete single-use invitation code.
crabfarm farm join cf1-PASTE-THE-CODE-HERE --name notebook
crabfarm status
```

CLI create/join starts the node in the background; UI setup requires an explicit
**Start node** action. Only the first machine creates the farm. To leave an
existing farm before joining another, use `crabfarm farm leave` (add `--yes` on
the machine that created it); the old identity is backed up under `left-farms`.
For optional startup at sign-in, use `crabfarm service install`.

### Cargo routing

```powershell
crabfarm route install   # once per machine; Windows prepends user PATH
crabfarm route enable    # from the repository or any worktree
# Open a new terminal after PATH setup:
crabfarm route status
cargo build --release
```

On macOS/Linux, add the printed PATH line yourself. Use `crabfarm route disable`
to disable a repository, `CRABFARM_ROUTE=off` to bypass routing for a process,
and `crabfarm route uninstall` before removing Crabfarm. Rerun
`crabfarm route install` after updates to refresh the dispatcher.

### Alternative Cargo wrapper configuration

For a one-off build or a project without Git, use A. B and C are alternatives
that write machine-local Cargo configuration rather than enabling routing.

**A. One command, nothing changed.** Use `crabfarm cargo` instead of `cargo`:

```powershell
crabfarm cargo build --release
```

`cargo crabfarm build --release` does exactly the same (cargo runs the `cargo-crabfarm` program the installer puts next to `crabfarm`).

**B. Per project.** In the project folder:

```powershell
crabfarm enable
```

This adds two lines to `.cargo/config.toml` of that project (`rustc-wrapper` and `jobs`; three when you already use a wrapper such as `sccache`, which is kept on a line of its own, see below; nothing else is changed, your comments stay). From then on plain `cargo build`, `cargo check` and `cargo test` use the farm. It prints the `jobs` value it chose (your cores plus the free cores in the farm) and how to change it: `crabfarm enable --jobs 40`. Undo with `crabfarm disable`.

Run it anywhere inside the project: in a workspace it writes to the workspace root (cargo ignores a `.cargo/config.toml` inside a member), and it prints which directory it chose. If you already use a wrapper such as `sccache` (in the project, a parent folder or `%USERPROFILE%\.cargo\config.toml`), crabfarm keeps it for the compiles that happen on your own machine and restores your setting on `crabfarm disable`. If the environment variable `RUSTC_WRAPPER` or `CARGO_BUILD_RUSTC_WRAPPER` is set, cargo uses that instead of the config file: `enable` warns, and plain `cargo build` does not use crabfarm until you unset it. `crabfarm cargo build` (option A) works anyway and keeps that wrapper for local compiles.

Do not commit the file: it contains the path of `crabfarm.exe` on your machine. When git already tracks the project's `.cargo/config.toml` (shared linker or target settings), `enable` refuses and changes nothing; use `crabfarm cargo build` (option A) or `crabfarm enable --global` there, or `crabfarm enable --force` if you will keep the change out of commits. When the file is new, `enable` reminds you that git does not ignore it.

**C. Everywhere.** `crabfarm enable --global` does the same in `%USERPROFILE%\.cargo\config.toml`, so every Rust project on this machine uses the farm. Undo with `crabfarm disable --global`. If the node is not running, builds just run locally; nothing breaks.

**IDE and rust-analyzer.** With B or C, rust-analyzer's background `cargo check` also runs with crabfarm as the wrapper, so library crates it checks can be compiled by the farm too. If your editor behaves oddly, run `crabfarm disable` in the project and tell us. Tools that set the `RUSTC_WRAPPER` environment variable themselves (some CI scripts) override the config file; then crabfarm is simply not used.

### Headless administration

```powershell
crabfarm status
crabfarm status --watch # live view while building
crabfarm status --json
crabfarm activity --search my-crate --destination remote --limit 20 --json
crabfarm machines list
crabfarm machines test worker --reverse
crabfarm farm addresses # candidate invite addresses; does not issue a code
crabfarm node --start   # request a background start; check status for readiness
crabfarm node --restart # interrupts active node work; does not change autostart
crabfarm node --stop
```

Use names from `machines list` or use a full node ID if names are duplicated.
The former Remote Build sample and coordinator admission checks are historical;
they are not part of the assist-only workflow.

```powershell
crabfarm settings show --json
crabfarm settings build-mode adaptive
crabfarm settings proc-macro-policy strict
crabfarm settings capacity --slots 4 --local-slots 2 --accept-remote true
crabfarm settings cache --enabled true --retain-blobs true --worktrees true --entries-max-gb 10 --max-gb 20 --max-age-days 3
crabfarm cache stats    # entries, disk size and hit counters
crabfarm cache clear    # clear cached results on this machine
crabfarm cache path
crabfarm cache open
crabfarm cache relocate D:/crabfarm-cache --migrate # stop the node first
```

Settings changes apply live when the node confirms them; when it is stopped,
they are saved for its next start. Capacity and cache policy flags replace the
whole group. Cache relocation keeps the old folder; use `--empty` instead of
`--migrate` if you don't want to copy its contents.

```powershell
crabfarm route remember --path .
crabfarm route list --json
crabfarm route status --path . --json
crabfarm route test --path . --demo # after enabling the wrapper route
crabfarm doctor --path .            # inspect without changing routing
crabfarm doctor --maintain --path . # explicit opt-in to repair/setup routing
```

Run `crabfarm <command> --help` for all options. A repository test without
`--demo` may run build scripts from the selected project; use it only on trusted
code. A passing repository check does not prove remote execution; check `activity`.

## macOS and Linux

Install from a terminal. It never uses sudo and puts the programs in `~/.local/bin`:

```sh
curl -fsSL https://github.com/tanynguyen97/crabfarm/releases/latest/download/install.sh | sh
```

(Or download `install.sh` and the archive, then run
`sh install.sh ./crabfarm-<version>-<target>.tar.gz`.) Make sure `~/.local/bin` is
on your `PATH`: `crabfarm path add` prints the line to add to your shell profile.
Build the companion separately using [ui/README.md](../ui/README.md#run), or use
the CLI reference above. Optional `crabfarm service install` starts the node at
login through a LaunchAgent on macOS or a systemd user service on Linux.

For experimental mixed-OS delegation, see the [Mac worker trial](#try-a-mac-as-a-worker-for-a-windows-build).
For submitting Windows-target builds from macOS, see the [macOS node guide](MACOS.md).
Config paths are
`~/.local/share/crabfarm/config.toml` on Linux and
`~/Library/Application Support/dev.tanynguyen97.crabfarm/config.toml` on macOS.
