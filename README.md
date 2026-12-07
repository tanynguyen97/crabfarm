<p align="center"><img src="assets/logo.svg" alt="crabfarm" width="160"></p>

# crabfarm

### Adaptive scheduling for concurrent builds

Select **Adaptive** in the UI's Settings → Build mode, or set
`build_mode = "adaptive"` in the Crabfarm data home's `config.toml`, then
restart the node. Eligible jobs prefer remote workers. Local compiler starts
(including linking, incremental builds and Clippy) share a FIFO queue across
Cargo invocations using the same data home, and wait for CPU/RAM headroom.
Defaults: CPU below 85%, at least 1 GiB or 10% RAM reserved, and a 1 GiB
estimated budget per compiler. Tune `adaptive_cpu_percent`,
`adaptive_memory_reserve_mb` and `adaptive_job_memory_mb` in that config.
Queued jobs keep their IPC connection alive instead of timing out. This is
admission control, not a hard memory limit; build scripts and unrelated tools
are not queued, and a missing node retains ordinary local fallback.

[![ci](https://github.com/rennerdo30/crabfarm/actions/workflows/ci.yml/badge.svg)](https://github.com/rennerdo30/crabfarm/actions/workflows/ci.yml)

Distributed `rustc` over a peer-to-peer farm of your own machines. Your notebook builds with your desktop's cores. The binaries run on Windows, macOS and Linux; a farm of Windows machines is what 1.0 distributes (see Status).

Website: https://crabfarm.renner.dev

> Status: crabfarm 1.0 distributes builds between Windows machines (same compiler on every machine). Mixed-OS farms are planned. See [docs/DESIGN.md](docs/DESIGN.md).

## Desktop companion

The optional native desktop UI shows your farm's machines and build activity,
with controls for Cargo routing, scheduling, cache management and diagnostics.
It supports light and dark themes, accent colors and a Windows tray, using Rust
and iced with software rendering. See [ui/README.md](ui/README.md) to build it;
release archives and the Windows installer currently include the CLI, daemon
and Cargo dispatcher, but not the companion.

**Machines · light theme**

![crabfarm Machines page in the light theme, showing the local Garden PC and a Farm desktop worker](assets/screenshots/machines-light.png)

**Appearance settings · dark theme**

![crabfarm Appearance settings in the dark theme, with System, Light and Dark choices and four accent colors](assets/screenshots/appearance-dark.png)

These images are rendered from the actual UI with sample data.
[Image sources and regeneration](assets/screenshots/README.md).

## Install

New here? The [getting-started guide](docs/GETTING-STARTED.md) walks through installing, creating a farm, joining a second machine and using it in a Rust project.

- **Windows:** run `crabfarm-<version>-setup.exe` from the [Releases page](https://github.com/rennerdo30/crabfarm/releases). It installs per user (no admin rights) and offers to add crabfarm to `PATH` and to start the node when you sign in. The `.zip` is the same without an installer.
- **macOS and Linux:** `curl -fsSL https://github.com/rennerdo30/crabfarm/releases/latest/download/install.sh | sh` (no sudo; checks `SHA256SUMS.txt`; installs into `~/.local/bin`).

- **GitHub Releases:** download the archive for your platform from the [Releases page](https://github.com/rennerdo30/crabfarm/releases) (Windows, Linux and macOS, x86_64 and aarch64), check it against `SHA256SUMS.txt`, unpack it and put `crabfarm`, `crabfarmd` and `cargo-crabfarm` on your `PATH`. The binaries are not code-signed, so Windows SmartScreen or macOS Gatekeeper may warn on the first run. Each archive also has build provenance: `gh attestation verify <archive> --repo rennerdo30/crabfarm`.
- **From crates.io**, once 1.0.0 is published there: `cargo install crabfarm --locked`.

Install it on every machine of the farm. The node also runs without a terminal: `crabfarm service install` starts it at login (Windows Run key, macOS LaunchAgent, Linux systemd user service), `crabfarm node --stop` stops it.

## Quick start

### Using the desktop companion

Use the desktop companion to set up and manage your farm. It is not yet included
in release archives or the Windows installer; follow the
[companion build and launch instructions](ui/README.md#run) on each machine.
Keep `crabfarm-ui` beside the matching `crabfarm` and `crabfarmd` binaries.

1. **Create the farm on the first machine.** Launch `crabfarm-ui` and select
   **Create / join farm…** in the sidebar. Enter a machine name and leave the join
   code empty to create a farm. After setup, select **Start node** in the sidebar.
2. **Create an invitation.** On **Machines**, select **Invite machines**, enter
   an address reachable from the second machine (for example,
   `192.168.1.20:47070`), then select **Create single-use code** and **Copy code**.
   The code expires after 10 minutes. Only invite machines you own and trust.
3. **Join the second machine.** Launch its companion, select **Create / join
   farm…**, enter a machine name and paste the invitation code. Complete setup,
   then select **Start node**. The first machine's node must be running while
   the second machine joins.
4. **Check the connection.** Open **Machines** to confirm both nodes are
   connected and inspect their capacity. **Overview** and **Activity** show
   build activity.
5. **Enable Cargo routing on the machine where you build.** In
   **Settings → Cargo routing**, select a trusted Rust repository and use
   **Set up & repair** to enable routing for that repository and its worktrees.
   Review the PATH changes before confirming. Restart the companion and open a
   new terminal after PATH setup, then use ordinary `cargo build --release`,
   `cargo test`, or `cargo clippy` commands in that repository.

Use **Settings** for build scheduling, cache management and optional startup at
sign-in. On Windows, starting the node may require a private-network firewall
exception (see [Windows Firewall](#windows-firewall) below).

### CLI reference

For headless machines, scripts or troubleshooting, the equivalent CLI workflow
is shown below. You do not need to repeat it after setting up through the UI.

```sh
# On the desktop (once)
crabfarm farm create
crabfarm node            # keep running (own terminal)
crabfarm farm invite     # prints a one-time join code, valid 10 minutes

# On the notebook (once)
crabfarm farm join cf1-...@192.168.1.20:47070
crabfarm node            # keep running (own terminal)

# Then, instead of `cargo build`, in any Rust project on either machine:
crabfarm cargo build --release
cargo crabfarm build --release   # the same thing (cargo runs cargo-crabfarm)
crabfarm status          # peers, free slots, how many jobs ran where
crabfarm status --watch  # live view with slot bars, session deltas, and rates

# Or switch a project over once, so plain `cargo build` uses the farm:
crabfarm enable          # writes .cargo/config.toml; `crabfarm disable` undoes it
crabfarm enable --global # every project on this machine

# Or opt a Git repository and all its worktrees into automatic command routing:
crabfarm route install   # Windows: prepend user PATH; Unix: print shell setup line
crabfarm route enable   # run in the repo or any worktree; no project files changed
crabfarm route status   # check after opening a new terminal
```

- `crabfarm cargo <args>` runs your `cargo` with crabfarm as `RUSTC_WRAPPER` (this replaces a `rustc-wrapper` such as sccache from your cargo config for that run) and, unless you pass `-j`, a job count that covers your slots plus the free slots of the farm. If the node is not running it says so and builds locally.
- Only the first machine runs `farm create`; every other machine joins. A machine that created its own farm by mistake (or should move to another farm) runs `crabfarm farm leave` first: it stops the node and moves the old identity aside into `left-farms/` in the data directory (on the machine that created a farm it asks for `--yes`).
- `crabfarm doctor` checks the setup of this machine (and of the project it runs in) and says how to fix each problem; `--fix` repairs the safe ones (starts the node, points autostart at this install), and `--dump` writes a secret-free diagnostic bundle (config, toolchains, peers, counters, recent `node.log`; add `--out <file>` to save it). `crabfarm update` installs the newest GitHub release over this install (setup or `install.sh` installs; `--check` only looks, `--pre` takes release candidates), checked against the release's `SHA256SUMS.txt`.
- `farm invite` uses the first LAN IPv4 address of the machine and the node's port; pass `--addr host:port` for a VPN name or another address.
- Machines find each other through mDNS on the LAN and through the addresses in join codes and gossip. For a VPN or another subnet, list them in `config.toml`: `peers = ["desktop.tailnet:47070"]`. Settings (`slots`, `local_slots`, `prefer_remote`, `mdns`, ...) are in [docs/DESIGN.md](docs/DESIGN.md) section 12; the data directory is `%APPDATA%\renner\crabfarm\data` on Windows, `~/.local/share/crabfarm` on Linux, `~/Library/Application Support/dev.renner.crabfarm` on macOS (`CRABFARM_HOME` overrides it).
- Every machine runs the same node: it compiles for others and sends its own work out.
- Library crates and proc macros compile wherever there is free capacity. Linking, build scripts and incremental workspace crates stay local (use `--release` or a profile without incremental to distribute workspace crates).
- **Compile cache.** Every successful library compile is kept (default 10 GB, `cache = true`), on the machine that submitted it and on the peer that ran it, so a second build, a `cargo clean`, a branch switch or another machine in the farm reuses it instead of compiling again. Same compiler, same arguments, same sources and dependencies: same result, replayed with its warnings. `crabfarm cache stats` shows what it holds, `crabfarm cache clear` empties it, `crabfarm status` counts hits. A crate that compiles without a proc macro is cached after a local run too. A crate that uses a proc macro (which can read any file while rustc runs) is cached only from a run on a peer, where only the files crabfarm ships exist; its local results are never stored, so a macro that reads an outside file cannot be served stale (one that reads it only when it exists cannot be detected). `crabfarm cache stats` counts the local results not cached. Only built-in targets are cached. Reuse needs the same paths: the project must sit at the same path on the other machine (or after a branch switch), because rustc writes paths into its output; another path is a miss. Paths in `local_only` and `sensitive` are never cached.
- Mutual TLS 1.3 between farm members only. Cached blobs on other machines are encrypted with the submitting machine's key.
- Anything unusual falls back to a local build, so the output is always correct. `crabfarm status` counts every fallback by reason.

### Windows Firewall

The first time `crabfarm node` listens on the network, Windows asks whether to allow it; answering needs administrator rights. Allow `crabfarm` on **private networks** for TCP port 47070 (or the port in your `listen` setting) on the machine that does the work (your desktop). Without it other machines cannot reach this node, and it can only work as a submitter. A notebook that only sends work needs no rule: it connects outward. Set `accept_remote_jobs = false` in its `config.toml` and list the desktop under `peers`; to avoid the prompt entirely also set `listen = "127.0.0.1:47070"` there. The local connection between cargo and the node uses `127.0.0.1` only and needs no rule.

## Trust model
Automatic routing covers `cargo build`, `check`, `test`, `clippy` and their built-in
short forms in enabled repositories only. Current/future Git worktrees share the
setting; another clone does not. Other commands pass through unchanged. Use
`CRABFARM_ROUTE=off` to bypass routing for a process, `crabfarm route disable`
to opt a repository out, and `crabfarm route uninstall` before removing Crabfarm.
Shell aliases/functions and IDEs using an absolute Cargo path can bypass the
dispatcher. The companion's **Cargo routing** page offers setup and on-demand checks.
After updating Crabfarm, rerun `crabfarm route install` to refresh its dispatcher copy.


Farm members run each other's proc macros and compile each other's code. Only join machines you own. Details and what is out of scope: [SECURITY.md](SECURITY.md).

## Repository architecture

The project is a nine-package Cargo workspace. The root `crabfarm` package keeps
the `crabfarm`, `crabfarmd` and `cargo-crabfarm` binaries; seven libraries under
`crates/` separate protocol, platform, compiler, storage, networking, node runtime
and shared management. The optional `ui/` package depends on management, not the
node engine. It is non-default and unpublished, so normal backend builds do not
compile GUI dependencies. All packages share the root `Cargo.lock`.

See [docs/DESIGN.md](docs/DESIGN.md#crate-architecture) for the ownership and
dependency map, [docs/CONTRIBUTING.md](docs/CONTRIBUTING.md) for checks, and
[AGENTS.md](AGENTS.md) for repository agent rules.

## More

- [docs/DESIGN.md](docs/DESIGN.md): how it works
- [docs/ROADMAP.md](docs/ROADMAP.md): proposed build delegation and performance improvements
- [docs/FIELD-NOTES-CCM.md](docs/FIELD-NOTES-CCM.md): one real deployment, measured, including what stays local
- [docs/FIELD-NOTES-NETWORK.md](docs/FIELD-NOTES-NETWORK.md): the path between two machines, and why a relayed link is slow
- [CHANGELOG.md](CHANGELOG.md): what changed
- [SECURITY.md](SECURITY.md): reporting a vulnerability, trust model
- [docs/RELEASING.md](docs/RELEASING.md): how releases are made

Retained job inputs save uploads even when a crate still compiles on a peer;
`crabfarm status` and Settings > Cache report input reuse separately from result
hits. Worktree sharing defaults on for eligible registry dependencies on Windows
x64 MSVC with Rust 1.100+. It requires the same registry source paths and protocol
10 throughout the farm. Stable paths can change artifact and debug information.
Set `cache_worktrees = false` or turn it off under Settings > Cache. See
[DESIGN section 16](docs/DESIGN.md#16-compile-cache-cf-28).

## License

MIT, see [LICENSE](LICENSE).
