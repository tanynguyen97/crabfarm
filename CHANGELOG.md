# Changelog

## Unreleased

## 1.2.6

- Add remote pinned esbuild transforms (`crabfarm js transform --farm`,
  protocol 20) with `[[esbuild_tools]]` worker pins (`crabfarm js worker`),
  `crabfarm js pin --save`, and one-click setup/repair for Node.js repositories.
- Run local npm `check`/`test` scripts for Node.js repositories with offline,
  isolated settings and name the failing script in repository diagnostics.
- Track verified local incremental library outputs that use native search or
  link flags and incremental proc-macro builds, so their dependents do not fall
  back locally with `UnknownDependency` or leave false missing-record warnings
  in `crabfarm doctor`.

## 1.2.5

- Retire whole-project Remote Build and remote linking. Existing legacy routes
  are refused before Cargo starts and can be migrated explicitly with
  `crabfarm route migrate` and `--yes`; wrapper routing keeps eligible library
  and metadata compilation on the farm while Cargo orchestration, native linking,
  proc-macro builds and tests stay local.
- Remove Remote Build hosting, approvals and route controls from the CLI,
  management layer and desktop UI, preserving compatibility refusals for older
  peers and saved routes.
- Add experimental local `crabfarm js` commands for a pinned esbuild transform
  of one JavaScript or TypeScript source file, with tool hash/version checks and
  atomic output publication.
- Show confirmed setup-repair actions in repairable Crabfarm diagnostics and
  keep inline feedback while repairs run.

## 1.2.4

- Virtualize large Activity pages so rendering stays responsive while preserving
  exact row heights for wrapped crate names.
- Fix a Windows uninstall that could hang when a tray companion UI was started
  at install; setup and uninstall now ask the companion to quit (`crabfarm ui --quit`).
- Keep the automatic-update choice when saving appearance settings, and fix the
  Remote Build dispatcher refusal test on CI.
- Expose companion administration in the CLI: live settings, filtered build
  activity, directed machine tests, repository inventory and probes, cache
  relocation, and detached node start/restart. Add JSON to the main inspection commands.

## 1.2.3

- Fix a Windows Cargo dispatcher upgrade failure when a legacy dispatcher is
  still running, and show retry instructions if Windows blocks replacement.

## 1.2.2

- Fix Windows Remote Build failures by passing standard drive paths to Cargo
  and native MSVC tools instead of extended-length paths.
- Raise the Remote Build artifact limit from 12 MiB to 32 MiB per file.
  Remote Build clients and coordinators must both update to protocol 17.
- Wrap long crate names in the Activity table so they remain readable.
- Shorten Remote Build hosting, repository routing and coordinator messages while
  keeping trust warnings, workspace approval and no-local-fallback guidance.

## 1.2.1

- Use one live Remote Build coordinator opt-in (`remote_build`, off by default).
  Existing enabled coordinators now also permit retention, crates.io downloads
  and worker delegation when their prerequisites are met; the former separate
  coordinator flags are ignored and automatically removed from writable configs
  on node startup or settings reload. The sender's coordinator check explains refusals.
- Add a Repo column before Crate in the Activity table, and make Activity
  search match the crate name or the repository name. The repository name is a
  short metadata-only display basename; requires protocol 16.
- Keep recently used dependency closures ahead of inactive history during graph
  eviction, reducing avoidable `UnknownDependency` local builds under load.

## 1.2.0

- Stop a node that is still starting: authenticated shutdown is answered
  during the listener bind and toolchain scan instead of waiting for a
  cold start to finish, so installers no longer fail over a starting node.
- Route ordinary Cargo build, check, test and clippy commands to a chosen
  Remote Build coordinator per repository, with no local build fallback.
- Give local incremental library artifact verification time to finish under
  load instead of silently losing dependency records after two seconds.

- Show the crabfarm version running on each machine on its machine card.

- Move machine setup into Settings, show repository results inline, and
  only show repository diagnostics when a check has something to report.

- Highlight newly appearing Activity rows in calm blue.

## 1.1.7

- Harden remote MSVC executable linking with complete artifact contracts
  and bounded AMD64 COFF validation of executable rlib members. Allow bare
  `-C no-vectorize-loops` and `-C no-vectorize-slp` switches for library
  delegation, and stop double-counting dependency inputs in the transfer
  budget.

- Defer automatic desktop updates until the node has been idle for five
  minutes (work arriving during staging defers and retries the update),
  show the release changelog from Software Updates, and start a stopped
  node when the UI is opened again.

- Block desktop maintenance when the CLI on PATH belongs to a different
  install than the UI's sibling CLI, retaining the read-only findings and
  reporting that no changes were made.

- Overhaul the Repositories tab: saved repositories in one grouped list
  with inline expandable direct card actions, filterable cards with folder
  checks first, and human-readable input-reuse sizes. Fix the repository
  test path and result display, and simplify build settings guidance.

- Redesign the Overview session card and activity summary, separate the
  activity table page-size control from the filters and move it to the
  summary row, show system CPU capacity in Settings, and move setting
  explanations into tooltips.

## 1.1.6

- Verify ordinary Rust dependency closures for remote MSVC linking:
  explicitly mapped, content-addressed rlibs from the verified closure may
  extend the linker library allow-list, while jobs carrying proc-macro
  libraries remain ineligible for the executable linking profile.

- Add a remembered Repositories tab to companion Settings: a machine-local
  inventory that imports existing CLI routing opt-ins and runs explicit,
  bounded Cargo check probes; probes never change routing, start a node or
  install a compiler.

- Start the node after every successful desktop update, even when it was
  stopped beforehand; a failed replacement still attempts to restart a node
  that was running.

- Improve Overview metrics with separate local, remote and serving job
  counts, remote failure and cache hit rates, move the connection test
  explanation to a tooltip, and improve the appearance color palette layout.

- Add a bounded physical-machine MSVC validation gate and probe scripts for
  native link inputs, cdylib/dylib/staticlib artifacts, debug companions,
  custom targets and the clippy driver, plus roadmap investigations of
  learned placement, shared cache identity and batch input costs.

## 1.1.5

- Interoperate with audited peer protocols 12 through 15 in both
  directions while the wire version stays 15. Ordinary jobs are translated
  to the legacy layout without dropping fields; jobs that require an MSVC
  link profile are never downgraded and fall back locally instead, counted
  as before. Unknown or future peer versions still run locally.

- Add age-based cleanup for compiled results: blobs and index entries
  unused for `cache_max_age_days` (default 3 days; zero disables it) are
  removed during maintenance even below the size limit, while pinned blobs
  and retained job inputs are unaffected. Move the cache clear action into
  local storage settings, and retain farm cache capacity throughout result
  replay.

- Improve repository routing in the companion: clearer routing controls
  and dispatcher setup, plus a warning when the selected repository has no
  Cargo routing.

- Record served compile timings and compare local and remote times by
  source size in a chart; present local decisions in a table, show node
  lifetime metrics on Overview, track running-job peaks while the companion
  is unfocused, and add a back-to-top control.

- Let a confirmed desktop update stop and restart a running node, show
  Last checked as relative time, and restart the UI automatically after
  installation.

- Refactor settings transactions into management, serialize settings
  application under a cross-process lock, and separate IPC session routing
  from compiler lifecycle behind a focused peer registry.

## 1.1.4

- Allow stable desktop updates from any complete executable bundle, including portable and Cargo locations, by replacing the current folder while preserving unrelated files and separate installer registrations.

- Add macOS and Linux tray support with close-to-tray, Open/page shortcuts,
  Refresh and Quit actions that keep the node running. Linux uses the desktop's
  StatusNotifier host and restores the window if that host disappears.

- Retain CI and GitHub release automation; remove unused Pages and crates.io
  workflows. Add Linux UI and Windows executable checks, skip compilation for
  known documentation-only PRs, and require successful CI for the exact tagged
  commit before building a release. Refresh draft notes on reruns and link
  installation guidance directly to the repository.

## 1.1.3

- Add read-only macOS setup diagnostics to Doctor and companion checks. Separate
  advertised Windows worker compiler/target compatibility from optional local
  cross-link tools, with manual installation guidance and no automatic installs.

- Document macOS worker and submitter workflows, Windows-target check/clippy,
  local MSVC linking with cargo-xwin and Homebrew's separate `lld` formula,
  plus native-tool, Rust flag, test execution and cache limits.

- Use the tanynguyen97 namespace for default Windows/macOS data and storage
  paths and the macOS startup label. Point updates, installers, release tooling,
  package metadata and website links at the tanynguyen97 fork. Existing data is
  not migrated automatically; `CRABFARM_HOME` can select an existing data home.

- Update Windows uninstall guidance to cover Cargo routing, quitting the companion
  UI and recovery for routing or project-local wrapper entries left behind.

## 1.1.2

- Add Settings > Updates for stable installer-owned desktop builds, with
  background release checks, download progress, verified staging, rollback on
  replacement failure and opt-in installation/restart when the node is stopped.
  Include the desktop UI in the Windows setup.

- Include the desktop UI in all Windows, macOS and Linux release archives and
  install it with `install.sh` when present. Preserve release tags for the UI
  build-channel label.

- Add opt-in remote linking for dependency-free binaries and test harnesses on
  Rust 1.100.0 Windows x64 MSVC. Both nodes verify compiler, linker, sysroot and
  native library contents; the executor audits effective linker inputs before
  publishing executable outputs. Tests execute locally, unsupported profiles
  fall back locally, and linked results bypass caching. Requires protocol 15.

- Delegate metadata-only binaries and test harnesses for Cargo check commands,
  with verified output publication, exact cache reuse and existing fallback
  policies. Other linking requires the controlled profile above. Added in protocol 14.

- Let the submitting operator declare extra files for eligible packages. Exact
  results track each file's content; missing or protected files keep work local.

- Record verified artifacts from supported local incremental libraries so their
  downstream libraries can delegate during Cargo's pipelined builds. Requires
  matching protocol 13 wrappers and nodes.

- Rank the reasons builds stayed local in build reports, status/watch and UI
  Activity. Show what to check and distinguish intentional local work from
  blocked delegation and retries.
- Protocol 12 moves publication of verified output files to the submitting wrapper and records remote/cache success only after explicit acceptance. Update the wrapper and all nodes together. Protocol 13 clients can read status and activity from audited protocol 7–12 nodes.
- Build acceptance uses planned output paths and platform-correct environment names. Cache format 4 makes older result entries miss without deleting them.
- Farm membership publishes the peer book and identity under a single commit marker; machine diagnostics cannot initiate toolchain installation. Status watch detects restarts by instance, and Windows verification uses the UI worktree lifecycle gate.

## 1.1.0

- Show retained-input reuse separately from compiled-result hits in Settings >
  Cache, status/watch and cache stats, with unique uncompressed byte/blob counts
  committed when remote compilation starts.
- Enable stable compiler paths and conservative registry-result sharing
  across worktrees, including authenticated local/farm replay into the current
  output directory. Sharing is on by default for eligible invocations and can
  be turned off in Settings. Protocol 10 carries the explicit policy; cache format 3 invalidates older entries.
- Show farm machine roles and membership, and recover the farm owner role.
- Organize Settings into fixed subtabs with single-row boolean controls and
  collapsed advanced options; preserve background brightness across dialogs.
- Support startup controls for persistent Windows data homes and update their
  confirmed actions and status reliably.
- Animate Activity updates, simplify filters and pagination, and show relative
  start times with full local timestamps in tooltips.
- Compare local and remote compile times by crate size, and follow the selected
  main color in the header crab artwork.

## 1.0.6

- Retain jobs served for peers in Activity with requester, status, timing and a
  Serving filter. Record interrupted attempts as disconnected and preserve
  separate records for retries. Protocol 9 adds the serving destination; the
  read-only observer continues to support protocol-7/8 nodes.
- Apply node capacity and cache settings without restarting the daemon.
- Add an optional minimize-to-tray preference and improve node controls, status
  notices, modal layering and running-job chart tooltips.
- Improve dependency diagnostics across Cargo artifact layouts with bounded
  library-output scanning.
- Update locked dependencies.

## 1.0.5

- Restore orange as the companion's default accent and add saved theme and
  main-color preferences.
- Follow the Windows app appearance preference reliably in System mode.
- Show the crab logo in the companion navigation.
- Simplify companion diagnostics with one-click setup and maintenance actions.
- Add explicit Stop and Restart choices to the companion's node control dialog.
- Show the cache storage path and add confirmed, verified cache folder migration.
- Keep node autostart alive while network interfaces initialize, and preserve
  background operation when console signal registration is unavailable.

## 1.0.4

- Polish compact navigation, add a labeled running-jobs color legend and replace
  default scrollbar rails with slim, theme-aware handles and transparent tracks.

- Preserve primary-action label contrast on hover/press in both themes and give
  wrapped action groups consistent spacing, with compact-card layout regressions.

- Restyle the companion with coordinated light/dark surfaces, section cards,
  outlined navigation icons, clearer typography and action hierarchy, polished
  inputs/dialogs and contrast-tested presentation tokens.

- Migrate the optional desktop companion from GPUI Kit to exact-pinned iced 0.14.0
  with tiny-skia software rendering. Preserve all six pages, management actions,
  native folder picking, read-only metadata selection, secure join-code input,
  worker polling and Windows tray/minimize behavior. No GPU, WebView or shader
  compiler is required. Native cross-platform acceptance remains outstanding.

## 1.0.3

- Refresh local cache usage automatically while the companion's Cache page is
  focused and visible, and add an Open cache folder action.
- Keep the companion's asset tests in an adjacent test module to satisfy the
  workspace architecture checks.
- Let the Cargo routing page pick a repository or worktree directory with the
  native folder picker; typing an absolute path still works.
- Remove the companion's sidebar Refresh status button; status still refreshes
  automatically while focused and on demand from the tray menu. Move Join another
  farm from the sidebar to the Machines page.
- `crabfarm path add` now puts its folder in front of an earlier `crabfarm`
  install instead of appending behind it (and reports the reorder), so the
  install you run it from is the one a new terminal finds.
- Doctor separates the Cargo dispatcher from the `crabfarm` CLI: `route install`
  never puts `crabfarm` on PATH, the routing hint names the actual next step
  instead of repeating the setup, and `path add` is described correctly (it
  takes no path argument).
- The companion's routing page and install confirmation say the same: the
  dispatcher is `cargo` only, and `crabfarm path add` is what puts the command
  itself on PATH.

## 1.0.2

- Add opt-in `crabfarm route install|uninstall|enable|disable|status`: a native Cargo
  dispatcher routes build/check/test/clippy for registered Git repositories and all
  their worktrees, without changing project files or replacing Rustup. Windows
  setup explicitly prepends user PATH; Unix prints a shell setup line.
- Resolve underlying Cargo explicitly to prevent dispatcher recursion; preserve
  native arguments, toolchain selection, wrapper chaining and user job counts.
  Bound CLI children and cancel only owned trees on Ctrl+C.
- Add the companion's Cargo routing setup/check page, confirmed machine/repository
  opt-ins and background-worker checks. Doctor explains routing without changing it.

## 1.0.1

Changes since 1.0.0-rc.9:

### Native desktop companion

- Add the optional `crabfarm-ui` companion using exact-pinned GPUI Kit 0.11.0 and its standard native GPU backend. The application is Rust-only: no HTML/CSS/JavaScript frontend, Tauri, browser engine or WebView. GUI dependencies stay in the separate `ui/` crate, not the CLI or daemon.
- Add six tabs: Overview for readiness and available capacity; Machines for peer status, compatibility, slots and toolchains/targets; Activity for job history; Cache for usage and hits; Diagnostics for Doctor findings; Settings for themes, startup controls and read-only capacity settings.
- Add explicit farm creation/joining, CA-holder invitations with a user-entered reachable address, node start/stop, per-user startup enable/disable and confirmed local cache clearing. Setup never starts the node or enables startup automatically; exiting the companion leaves the node running.
- Add system/light/dark themes, centered and height-bounded scrolling dialogs, blocking modal overlays, independently scrolling navigation and pinned sidebar actions. Keep settings and setup reachable at the minimum window size.
- Add Windows tray reopen/quit actions, close/minimize-to-tray behavior, recognizable embedded crab artwork for tray/window/Explorer icons, and console-free debug as well as release UI builds. Without a tray, normal close/minimize behavior is preserved; macOS/Linux tray support is not implemented.

### Persistent job activity

- Replace the counters-only Activity view with recent submitted jobs, newest first: crate name, local machine or remote peer, cache reuse, queued/running/result state, full UTC submission date/time, elapsed time and local fallback reason. Keep node-wide summary counters as secondary information.
- Persist metadata in owner-only `activity.json` in the node data directory for seven days, capped at 10,000 jobs. Prune on load, changes and reads, with periodic disk cleanup; display 100 rows per page.
- Write atomic file replacements from a dedicated background thread with bounded/coalesced notifications. Retry write failures with metadata-free warnings and flush pending writes when history is dropped. Abrupt termination can lose the latest pending updates.
- Mark unfinished retained jobs disconnected after a restart. Refuse unreadable/corrupt history rather than silently overwrite it. Never retain source contents, arguments, paths, environment values or compiler diagnostics in history. Jobs that bypass the node are not recorded.
- Append authenticated-local-IPC-only `QueryActivity` and `RecentActivity` messages without changing existing frame encodings or peer protocol version 7. Older nodes report history unavailable rather than fabricated job records.

### Responsiveness, safety and correctness

- Run blocking farm operations on one background worker using typed requests and an injected nonblocking transport. Split backend operations, state/polling, dashboard rendering, dialogs, navigation and OS adapters into separate responsibilities.
- Refresh status serially every three seconds while focused. Automatic refreshes do not flicker the status message, disable controls or complete queued user actions. Cache scans and Doctor checks remain on demand.
- Clear stale readiness/capacity when status is unavailable; exclude offline, non-accepting, incompatible and known-failing peers from usable capacity. Preserve the last snapshot for unrelated operation failures and avoid suggesting farm setup until a successful refresh confirms no identity.
- Handle worker disconnection by clearing busy/stale readiness state and requesting a companion restart. Rejected submissions retain dialogs and inputs. Discard invitation replies from cancelled dialogs even if another invitation dialog has since opened.
- Conceal join codes, expire generated invitations from the UI after ten minutes, zeroize owned code buffers, and clear/destroy the masked join editor on submission or dismissal. Framework text/undo buffers do not guarantee zeroization; explicitly copied codes remain on the OS clipboard. Refuse default-startup access for custom data homes.

### Tests, documentation and delivery scope

- Add isolated backend, presentation-policy, worker/state, Windows adapter and headless dashboard regression tests. Cover six-tab layouts, minimum-size scrolling, modal blocking, setup input/focus/masking, confirmation routing, cancellation, themes, invitation expiry, polling and worker failure without touching the real farm.
- Add history tests for seven-day expiry, count limits/order, in-place updates, successful-result persistence, unfinished-job recovery and corruption handling. Update the design and companion documentation, and include native-framework research notes.
- The companion remains a development build and is not yet included in release installers. Capacity configuration is read-only in the UI; project integration, advanced configuration, Doctor repairs and diagnostic export remain in the CLI. No remote administration API is introduced. See `ui/README.md`.

## 1.0.0-rc.9

- **Live status view (`crabfarm status --watch`, CF-46):** Add `--watch` (`-w`) and `--interval <SECS>` (`-n`, default `1`, range `0.1..=3600`) to `crabfarm status`. Reuses one authenticated IPC connection (automatically reconnecting across node restarts), shows ASCII slot utilization bars for this node and every peer, tracks session counter deltas `(+N)` since watch started, computes live upload/download rates, renders flicker-free alternate-screen ANSI frames on TTYs (enabling Windows VT processing and respecting `NO_COLOR`), and prints the final snapshot cleanly on Ctrl+C.
- **Diagnostic dump (`crabfarm doctor --dump`, CF-47):** Add `crabfarm doctor --dump` (with optional `--out <PATH>` and `--log-lines <N>`, default 200; read-only, conflicts with `--fix`) to produce a safe-to-share bundle with doctor findings, effective `config.toml`, cargo/wrapper env and global/project configs, local and peer toolchains/targets with compatibility checks, all node counters, on-disk metadata (never reading keys, `ipc.token`, or `invites.toml`), and the tail of `logs/node.log`. `crabfarm doctor` also notes online peers with `accept_remote_jobs = false`.

## 1.0.0-rc.8

- **Dial-back stability & auto-recovery (CF-40):** Release the peer's dial-back handshake permit once the first request frame arrives (instead of holding it across the whole `rustc` job), so large peers (e.g. 32 slots) can serve more than 16 concurrent dialed-back jobs. Bound outgoing dial-back handshakes per peer (4) and overall (6, per-peer permit first) without blaming local queue waits on the peer, require 2 consecutive connection failures before pausing an already-working peer, re-probe online `FAILING` peers automatically after the 60 s pause, and reset `FAILING` on reconnect after being offline.
- **Proc-macro builds with pipelining (CF-41):** Promote pipelined transitive `.rmeta` dependencies in `depgraph` to their sibling `.rlib` files when compiling `--crate-type proc-macro` crates remotely, avoiding `required to be available in rlib format` failures.
- **Build-script probes stay local (CF-42):** Classify build-script compiler probes (`--out-dir` or primary input under `OUT_DIR`, e.g. `anyhow`, `thiserror`, `proc-macro2`, `autocfg`) as always local so expected probe errors are not sent to peers or counted as `RemoteCompileErrorRetry`.
- **Hardcoded local paths in `OUT_DIR` (CF-43):** Detect generated `OUT_DIR` `.rs` files that embed literal submitter paths (such as `khronos_api`) and run them locally instead of failing on a peer.
- **Clean-build `depgraph` & `doctor` accuracy (CF-44):** Raise `MAX_IPC_UNAUTHENTICATED` from 16 to 128 to match `MAX_JOBS`, write `node-unresponsive` only on a real 30 s silence timeout (not an immediate close/EOF), drain and FIN the IPC socket cleanly after `LocalDone`, count `unknown_dep.*` only on actual `UnknownDependency` fallbacks, ignore 0-byte `.rmeta` files from `cargo clippy --all-targets` `--test` targets in `crabfarm doctor`, and clarify incremental workspace / `clippy` crates in the `doctor` hint.
- **Observability (CF-45):** Log `TooLarge`, embedded local paths in `OUT_DIR`, failed job-connection causes (rate-limited for refusal floods), and the first 64 distinct `UnknownDependency` paths at `INFO` level; show a `CRABFARM_LOG=debug` + `node.log` path hint in `crabfarm doctor` whenever a warning or problem is reported.

## 1.0.0-rc.7

- Release candidate to test `crabfarm update` from 1.0.0-rc.6 (no other changes).

## 1.0.0-rc.6

First release, 1.0.0 (Windows to Windows farms).

- **Binaries:** `crabfarm` (`node`, `farm create|invite|join|leave`, `cargo <args>`, `status`, and the rustc wrapper mode that cargo calls), `crabfarmd` (the node without a console window) and `cargo-crabfarm` (`cargo crabfarm build` = `crabfarm cargo build`).
- **Farm identity:** a farm CA created on the first machine; machines join with a one-time join code (valid 10 minutes, single use) and get their own certificate.
- **Transport:** mutually authenticated TLS 1.3 between farm members only; no plaintext or anonymous mode. The local wrapper talks to the node over loopback with a per-start random token.
- **One-way networks (CF-34):** when this machine cannot connect to a peer (a notebook on a work VPN, NAT) but the peer can connect here, job and cache connections are opened by the peer on request (dial-back over the existing control connection). `crabfarm status` shows per peer how jobs reach it (`direct`, `dial-back`, `FAILING`) and warns when neither works. Protocol 7.
- **Distribution:** library crates compile on whichever machine has free capacity; linking, build scripts and anything unusual stay local, so the output matches a local build.
- **Cached inputs:** blobs kept on other machines are encrypted with the submitting machine's key; job sandboxes are deleted when the job ends.
- **Cargo pipelining:** metadata and dep-info results are relayed as soon as they exist, so cargo can start dependent crates before the full build finishes.
- **Hardening:** peer-supplied paths, toolchain specs and job specs are validated; the executor uses an environment allowlist and size caps; a job's whole process tree is killed on timeout; outputs that embed the sandbox path are rerun locally; connection, blob and discovery limits and idle timeouts guard against misbehaving peers; join codes, keys and environment values never appear in logs.
- **Install:** a per-user Windows setup (`crabfarm-<version>-setup.exe`: optional PATH entry and start at sign-in, no admin rights) and `install.sh` for macOS and Linux (checksum-verified, no sudo); `crabfarmd`, the node without a console window; `crabfarm service install|uninstall|status`, `crabfarm path add|remove`, `crabfarm node --stop`; `crabfarm enable|disable [--global]` so plain `cargo build` uses the farm (`enable` writes to the workspace root and says which folder it chose; an existing wrapper such as sccache, also one from a parent folder or `CARGO_HOME`, is kept for local compiles and restored by `disable`; a `RUSTC_WRAPPER` in the environment is warned about; a project config that git tracks is refused unless `--force`, since it would carry this machine's path into commits; new tables go below the comments that close the file); a step-by-step guide (`docs/GETTING-STARTED.md`, https://tanynguyen97.github.io/crabfarm/guide.html).
- **Publication:** MIT license, release archives for Windows, Linux and macOS (x86_64 and aarch64) with checksums and build provenance, a website at https://tanynguyen97.github.io/crabfarm.
- **Fails safe:** a missing peer, missing toolchain, network error or unsupported flag runs the job locally; fallbacks are counted in `crabfarm status`.
- **Setup and uninstall (CF-27):** a running node is stopped and the result checked; programs that cargo or rust-analyzer still run are renamed aside instead of failing the update; an uninstall that cannot remove files keeps its Installed apps entry, says so and exits non-zero (silent mode); the uninstaller removes a global `crabfarm enable --global` entry that points at this install.
- **Environment never-list (CF-27):** every `GIT_` name except a short list of build-script data names, plus C runtime, locale, allocator, Visual Studio/SDK discovery and OpenSSL configuration variables.
- **Compile cache (CF-28):** a built-in cache of rustc results, local and farm-wide, on by default (`cache = true`, `cache_entries_max_gb = 10`). Every successful remote-eligible compile, whether it ran here or on a peer, is stored under a BLAKE3 key over the compiler, the arguments with their client paths, the forwarded environment and the hash of every input; the next time the same invocation comes up its files are restored atomically and its warnings replayed, and the dep-info is checked like a remote result's, so cargo sees a normal run. A miss asks the online peers (one round trip, 300 ms limit) before compiling. Entries are encrypted with a farm-wide key that `farm create` makes and `JoinAccepted` hands out (**protocol 6**: install the same version on every machine); results from `sensitive` and `local_only` paths are never cached, nor are failed compiles, nor crates that read a file or variable outside what the key covers. A result of a local run is stored when no proc macro is in the crate's `--extern` closure; with one, only a result of a remote run is stored (the peer's sandbox held only the shipped files) and a local result never is, so a proc macro that reads a file outside the package directory is not served stale (`crabfarm cache stats` shows the count of local results not cached; a macro that reads an outside file only when it exists is not detected). Only built-in targets (`rustc --print target-list`) are cached, and a job under `sensitive` or `local_only` leaves nothing in the cache store. The wrapper sends its protocol version with `IpcAuth`; a node refuses another version with an error and the wrapper builds locally. Cache questions use the authenticated control connection (two at a time per peer), and the Apple `*_DEPLOYMENT_TARGET` variables are forwarded and in the key. `crabfarm cache stats|clear`, a cache line in `crabfarm status`, DESIGN section 16 and SECURITY.md describe it.
- **`crabfarm doctor` (CF-38):** checks farm membership, the node, autostart, PATH, a `RUSTC_WRAPPER` in the environment (which makes plain cargo bypass crabfarm), the project's wrapper config, how many of the project's built libraries crabfarm does not know (`UnknownDependency`), and per peer whether jobs reach it; one line per finding with the fix. `--fix` starts the node, points autostart at this install and clears a stale "node did not answer" marker; it never edits PATH, the environment, the firewall or project files. `crabfarm status` now splits `UnknownDependency` into dependencies cargo built without crabfarm and ones that changed since (CF-35).
- **`crabfarm update` (CF-37):** downloads the newest published GitHub release (`--pre`: release candidates too, `--check`: only report) over HTTPS from this repository's release URLs only, checks it against the release's `SHA256SUMS.txt`, and installs it: the Windows setup silently with the current PATH and autostart choices, or the release's `install.sh` into the same folder on macOS and Linux. A node that ran before runs again afterwards. `cargo install` and other installs are told what to do instead.
- **Faster fallback (CF-27):** opening a job on a peer has one 12 s deadline; a peer's addresses are tried at the same time.
