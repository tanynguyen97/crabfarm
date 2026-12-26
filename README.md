<p align="center"><img src="assets/logo.svg" alt="crabfarm" width="160"></p>

# crabfarm

[![CI](https://github.com/tanynguyen97/crabfarm/actions/workflows/ci.yml/badge.svg)](https://github.com/tanynguyen97/crabfarm/actions/workflows/ci.yml)

Put your other machines to work on your Rust builds. Crabfarm wraps `rustc`,
sends eligible compilation jobs to available peers, and restores their outputs
for Cargo. Each machine can submit work, compile for others, or do both.

![Crabfarm sharing Rust compilation across connected machines, with remote capacity and an active worker](assets/screenshots/machines-light.png)

**Turn spare CPU capacity into a shared Rust build farm.** See connected workers,
available remote slots and compilation activity in the desktop app.
The screenshot uses sample data rendered by the actual UI;
[screenshot sources](assets/screenshots/README.md) explain how to regenerate it.

This is the independently maintained [tanynguyen97/crabfarm](https://github.com/tanynguyen97/crabfarm)
fork. Setup instructions below apply to this repository.

The CLI and daemon build on Windows, macOS and Linux. **Distributed compilation
currently targets Windows-to-Windows farms with matching Rust compilers.**
Mixed-OS library delegation is experimental; see the
[Mac worker trial](docs/GETTING-STARTED.md#try-a-mac-as-a-worker-for-a-windows-build)
and [observed results](docs/FIELD-NOTES-MACOS.md). In mixed-OS builds, final linking,
build scripts, test execution and other ineligible work stay on the submitting
machine. For Windows-target checks and local MSVC linking from a Mac, see the
[macOS node guide](docs/MACOS.md), including the separate Homebrew `lld` dependency.

## What you get

- **A peer-to-peer build farm.** No central build server; nodes discover peers on
  the LAN or connect through configured addresses on a VPN.
- **An optional desktop companion.** Create and join farms, inspect machines,
  follow job activity, manage caches and adjust build settings from a native
  Rust UI with light/dark themes and a Windows, macOS and Linux tray.
- **Ordinary Cargo commands.** Opt a Git repository and its linked worktrees
  into routing, or use `crabfarm cargo` for individual builds. Existing compiler
  cache wrappers remain available for local compilation.
- **Scheduling controls.** Choose Automatic, Prefer remote, Prefer local or
  Adaptive, and set local capacity separately from capacity offered to peers.
- **Input and result reuse.** Retained inputs reduce uploads; compiled-result
  caching can skip `rustc` altogether. Eligible registry dependencies can share
  results across worktrees.
- **Build visibility.** Live status, persistent job activity, aggregate Cargo
  build reports and diagnostics show where work runs and why it falls back.

## Connect your machines

Use machines you own and trust, with compatible Rust toolchains installed and a
network path between them. Start with two Windows machines on the same LAN.

### Desktop setup

1. Launch `crabfarm-ui` on the first machine. Select **Create / join farm…**,
   enter a machine name and leave the join code empty to create a farm.
2. Select **Start node**. In **Machines → Invite machines**, enter an address
   reachable from the second machine, such as `192.168.1.20:47070`, and create a
   single-use code. Codes expire after ten minutes.
3. Launch the companion on the second machine. Select **Create / join farm…**,
   enter its name and paste the code, then start its node. The first node must
   be running while the second machine joins.
4. Check **Machines** for connected peers and compatible toolchains. Use
   **Test this → remote** to verify an actual remote compilation.
5. On the machine where you build, open **Settings → Cargo routing**, select a
   trusted Git repository and choose **Set up & repair**. Review the PATH
   changes, then restart the companion and open a new terminal.

You can now run ordinary `cargo build --release` in that repository. **Overview**
shows current capacity and activity; **Activity** shows individual jobs, cache
reuse and local fallback reasons. Setup does not enable startup at sign-in;
that is a separate option under **Settings → Startup**.

### Headless setup

The CLI provides the same farm setup without the companion. Create the farm
only on the first machine:

```sh
crabfarm farm create --name desktop
crabfarm node
```

Leave the node running. In another terminal on that machine, generate an invite:

```sh
crabfarm farm invite --addr 192.168.1.20:47070
```

On the second machine, replace the example code with the full invitation:

```sh
crabfarm farm join 'cf1-...@192.168.1.20:47070' --name notebook
crabfarm node
```

In another terminal, check the farm and build a project:

```sh
crabfarm status
crabfarm cargo build --release
```

`cargo crabfarm build --release` is an equivalent entry point. Each machine's
node must be running to participate. `crabfarm service install` explicitly enables
per-user startup at sign-in and starts the node; `crabfarm node --stop` asks a
running node to shut down.

## Use Cargo your way

| Workflow | Setup | Build command |
| --- | --- | --- |
| One build at a time | None beyond a running, configured node | `crabfarm cargo build --release` |
| A Git repository and its worktrees | `crabfarm route install`, then `crabfarm route enable` inside the repository | `cargo build --release` |
| Retired Remote Build route | Refresh with `crabfarm route install`, then run `crabfarm route migrate` and review; repeat with `--yes` to confirm wrapper routing | Legacy routes refuse before Cargo starts |
| Cargo configuration for a workspace | `crabfarm enable` inside the workspace | `cargo build --release` |

Routing handles `build`, `check`, `test`, `clippy` and their built-in short forms
in enabled repositories. Other commands pass through. Registrations cover
current and future linked worktrees; another clone needs its own registration.
No project files change. Windows routing installation prepends the dispatcher
directory to the user PATH; Unix installation prints a shell setup line.

After setup, open a new terminal and run `crabfarm route status`. Shell aliases
and IDEs using an absolute Cargo path can bypass the dispatcher. The dispatcher
installs `cargo` routing; `crabfarm path add` separately adds the Crabfarm command
folder to PATH. Set `CRABFARM_ROUTE=off` for a process to bypass routing, or use
`crabfarm route disable` to opt out a repository.

Older installations may have a PATH dispatcher that predates the Remote Build
retirement. Run `crabfarm route install` to refresh it before acting on a saved
legacy route. `crabfarm route migrate` is a read-only preview; only
`crabfarm route migrate --yes` converts that repository and all linked
worktrees to wrapper routing. Legacy routes refuse before Cargo starts and are
never silently retried locally. `crabfarm route uninstall` is refused while
legacy routes remain, so the refusal layer cannot be removed accidentally.

`crabfarm enable` instead edits the workspace's `.cargo/config.toml`; its
`--global` option applies to all projects on that machine. Use `crabfarm disable`
with the matching scope to undo it. Keep configuration containing machine-specific
executable paths out of version control.

Crabfarm preserves an existing compiler wrapper, such as sccache, as an inner
wrapper for local runs. Explicit Cargo job counts are respected. If the node is
unavailable or a job cannot safely run remotely, compilation falls back locally.

## Scheduling and cache behavior

**Settings → Builds** controls local slots, serving slots, remote-job acceptance
and build mode. Automatic weighs available capacity and upload cost. Prefer
remote uses an eligible free peer first; Prefer local uses local slots first.
Adaptive prefers peers and queues local compiler starts across builds sharing
the same data home until CPU and RAM headroom are available. Adaptive admission
is an estimate, so it does not impose a hard memory limit on the build.

![Build settings showing local and serving capacity and the Automatic, Prefer remote, Prefer local and Adaptive scheduling modes](assets/screenshots/builds-light.png)

The native UI shows sample settings; see [screenshot sources](assets/screenshots/README.md).

Release builds are a useful first test: incremental workspace compilation stays
local by default. Linking, build-script execution, test harnesses and
the final test harness link and `clippy-driver` also stay local, while eligible
library and metadata-only compilation can still use the farm. Proc-macro
consumers stay local under the strict policy; the macro's own eligible library
compilation may still be delegated. More machines help most when there is enough parallel compilation
to offset input transfer and returned artifact costs.

**Settings → Cache** distinguishes input reuse from compiled-result hits. A
retained input avoids another upload; a result hit restores compiler outputs
without compiling. Reuse requires compatible compiler identity, target, arguments
and tracked inputs. General result reuse remains path-sensitive. Worktree sharing
uses stable compiler paths for eligible registry libraries on Windows x86-64
MSVC with Rust 1.100+, and is enabled by default. It can change paths represented
in debug information; turn it off with `cache_worktrees = false` when needed.

Proc macros can read files outside tracked inputs. The default **Sandbox** policy
permits eligible consumer crates to use the farm when their inputs are eligible, with limitations for optional
external files. The proc-macro crate itself always compiles on the checkout host. Choose **Settings → Builds → Proc-macro inputs → Strict** to keep
those consumers local and bypass Crabfarm result reuse for them. See the
[cache design and limitations](docs/DESIGN.md#16-compile-cache-cf-28).

## Network and trust

Nodes use mutually authenticated TLS 1.3. Joining requires an invitation from the
farm creator. Peers receive the source needed to compile a job and may execute
its proc macros, so farm membership is a trust decision. Encrypted transport and
encrypted cached blobs do not hide active compilation inputs from the worker.
See [SECURITY.md](SECURITY.md) for the trust model.

The default peer port is TCP **47070**. Windows workers need an inbound firewall
exception for the actual node executable on private networks; allowing it may
require administrator rights. A machine that only submits can set
`accept_remote_jobs = false`. For a VPN or another subnet, use a reachable invite
address and configure static peers:

```toml
peers = ["desktop.my-tailnet.ts.net:47070"]
```

Configuration lives in `config.toml` under the data home. The existing default
paths are `%APPDATA%\tanynguyen97\crabfarm\data` on Windows,
`~/.local/share/crabfarm` on Linux and
`~/Library/Application Support/dev.tanynguyen97.crabfarm` on macOS. `CRABFARM_HOME`
overrides the location. The default storage folder is `ccache/` under that data
home. Existing upstream data is not moved automatically; set `CRABFARM_HOME`
to its existing folder to keep using it. Restart the node after manual
configuration edits.

Use `local_only` path prefixes to keep selected source trees on the submitting
machine. `sensitive` prefixes permit remote compilation but prevent retained
inputs; neither category enters the compiled-result cache. Configuration fields
and defaults are documented in [DESIGN section 12](docs/DESIGN.md#12-configuration-configtoml).

## Inspect and troubleshoot

```sh
crabfarm status --watch
crabfarm activity --destination remote --limit 20
crabfarm machines list
crabfarm settings show
crabfarm route status
crabfarm doctor
crabfarm cache stats
crabfarm doctor --dump --out crabfarm-diagnostics.txt
```

In the companion, use **Settings → Cargo routing → Check only** for diagnosis
and **Machines** for directional remote-compile tests. `crabfarm doctor --fix`
applies supported repairs, including starting the node and correcting its
autostart executable path.

See the [headless administration reference](docs/GETTING-STARTED.md#headless-administration)
for live settings changes, machine tests, repository probes, cache relocation,
and JSON output for scripts.

Routed Cargo builds print aggregate reports and save bounded history under
`<home>/build-reports/history.json`. Set `CRABFARM_BUILD_REPORT=0` for an invocation
to disable printing and saving. Node counters can include concurrent builds;
stage timings can overlap, so use wall time when comparing builds.

## Work on Crabfarm

The Cargo workspace contains nine packages: the root application, seven
libraries under `crates/`, and the optional `ui/` companion. Protocol, platform,
compiler, storage, networking, node runtime and management have separate owners.
The UI depends on management rather than the node engine. All packages share the
root lockfile.

Arrows point from a crate to its dependencies. The root application, node and
management each depend on all five shared libraries below; library names in the
lower block use the `crabfarm-` prefix.

```text
crabfarm-ui (ui/)
    |
    v
crabfarm-management <--- crabfarm (root) ---> crabfarm-node
    |                        |                  |
    +------------------------+------------------+
                             |
                             v
             Shared libraries (crates/)
             compiler ---> platform, protocol
             net --------> platform, protocol
             storage ----> protocol
             platform ---> protocol
             protocol      (wire messages; base layer)
```

Management controls the node through authenticated IPC and the daemon executable.
Node and management do not depend on each other.

Read [CONTRIBUTING.md](docs/CONTRIBUTING.md) for package-aware checks, self-hosted
build configuration and Windows worktree isolation. Before handing off changes,
preview and run the affected verification gate:

```sh
sh scripts/verify.sh --dry-run
sh scripts/verify.sh
```

- [Design](docs/DESIGN.md): architecture, execution, configuration and protocol.
- [Desktop companion](ui/README.md): UI features, builds and development lifecycle.
- [Roadmap](docs/ROADMAP.md): retire whole-project Remote Build and extend build assistance from Rust to JS/TS and C/C++.
- [Changelog](CHANGELOG.md): releases and unreleased changes in this fork.
- [Releasing](docs/RELEASING.md): version synchronization and release procedures.
- [Network field notes](docs/FIELD-NOTES-NETWORK.md): diagnosing direct and relayed links.

## License

[MIT](LICENSE).
