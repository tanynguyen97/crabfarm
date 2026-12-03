# crabfarm native desktop companion

An optional **Rust-only UI** using exact-pinned GPUI Kit 0.11.0, which selects
matching GPUI snapshot, component and asset dependencies. The standard GPUI
backend is used; GPUI Fast and JavaScript extensions are not enabled.
There is no HTML, CSS, JavaScript,
Tauri, browser engine, WebView2, npm dependency, or frontend build step. The CLI
and daemon do not depend on the GUI toolkit.

## Run

The selected future toolkit is **iced with software-only rendering (tiny-skia)**.
The current companion still uses GPUI Kit; no migration has been implemented.
See [the decision and local build measurements](../docs/UI-TOOLKIT-DECISION.md).

From the repository root, with the pinned Rust toolchain:

```sh
cargo build
cargo run -p crabfarm-ui
```

The UI is a non-default member of the root workspace and uses the root
`Cargo.lock`. Its backend dependency is `crabfarm-management`, not the application
facade or node runtime. Ordinary root builds do not compile GUI dependencies.

The app draws a native GPU-rendered desktop window. Windows uses GPUI's DirectX
backend and does not require WebView2. Linux builds need GPUI's native
X11/Wayland, graphics and font dependencies, not WebKitGTK. Windows release
builds additionally need the Windows SDK HLSL compiler (`fxc.exe`); GPUI accepts
a process-local `GPUI_FXC_PATH` when SDK discovery cannot find it. No installer,
service or persistent environment setting is changed by building the UI.

Put `crabfarm-ui` beside `crabfarm` and `crabfarmd` to use Cargo routing, node-start and sign-in startup
controls. Both manifests inherit the same machine-local target directory when
configured, so development binaries are normally already side by side. Release
installers do not yet include the companion.

### Development build location on the owner Windows PC

For build-only updates from committed **local `main`**, run in PowerShell 7.4+:

```powershell
./scripts/dev-watch.ps1          # initial build, then poll main every 10 seconds
./scripts/dev-watch.ps1 Once     # build current main once, unless already published
./scripts/dev-watch.ps1 Status   # print the last successful snapshot's JSON
./scripts/dev-watch.ps1 Stop     # stop this checkout's dev processes and watcher
```

The watcher does not fetch/pull, include uncommitted edits, launch applications,
restart nodes, install anything, or touch `release/`. Stop the foreground watcher
with Ctrl+C, or run `Stop` from another terminal: it stops only executables this
checkout's watcher produced (`bin/`, legacy snapshots and its keyed isolated target)
and leaves stable installs, `release/` and self-host debug builds running. One
watcher per checkout is enforced by a mutex. Failed builds retain the last
successful snapshot and retry after 60 seconds; a new main commit is picked up
after the current build finishes. `-PollSeconds` and `-RetrySeconds` override
those intervals. Each Cargo build has a 60-minute timeout and `--jobs 2`.

Git archives provide immutable source inputs, under gitignored
`.dev/build-watch/sources/`. The machine-local `.cargo/config.toml` is copied
verbatim into the snapshot: an existing absolute Crabfarm outer wrapper is required,
and environment wrapper overrides are refused rather than silently bypassed.
Inner cache settings are preserved. Cargo output is isolated outside the repository
in `crabfarm-dev-watch/<checkout-hash>` beside the configured target directory.
All four optimized executables live directly in `.dev/build-watch/bin/`. Copies
are staged and SHA-256 checked before swapping the complete directory and updating
`latest.json`, which contains the commit, directory and UTC build time. Publication
waits for executables using `bin/` to exit, retrying with backoff without stopping
them. Legacy snapshots are migrated on startup; any still in use are retained
until their processes exit. Build diagnostics overwrite `latest.build.log`; watcher messages do not print
compiler diagnostics. Archived sources have no Git identity and report UI channel
`dev`, even when main is tagged. Archived sources and old logs are cleaned after
each attempt. Cleanup never terminates processes or touches unrelated files.

The machine-local `.cargo/config.toml` selects
`O:\CodingCache\cargo-target\crabfarm-selfhost` for this checkout and its
worktrees for ordinary Cargo commands. For independent development instances,
use the worktree lifecycle helper (PowerShell 7.4+ on Windows):

```powershell
./scripts/ui-worktree.ps1 Start
./scripts/ui-worktree.ps1 Status
./scripts/ui-worktree.ps1 Stop
./scripts/ui-worktree.ps1 Build
./scripts/ui-worktree.ps1 Test
```

Run the script belonging to the desired worktree. It derives a stable directory
from that worktree's absolute path, under `crabfarm-ui-worktrees/<hash>` beside
the configured Cargo target directory. Start and Build build the UI and companion daemon
there; two worktrees can run different builds concurrently. Window titles and
tray tooltips identify each worktree. Stop targets only the recorded PID, with
matching start time and executable path, and leaves nodes/other UIs running.
Stop is forced process termination; use the tray's Quit for a graceful exit.
Stale records never authorize stopping an unrelated process. Lifecycle commands
are serialized per worktree and refuse to rebuild its recorded running UI.

When deleting an agent-owned worktree, record its exact helper-derived build
directory first and stop only its recorded UI/own builds. After worktree removal
succeeds, delete that worktree's exclusively owned external build directory too.
Do not delete shared caches, other worktree outputs, farm data or main's release
binaries. Retain output if ownership or active-process checks are uncertain. See
[worktree cleanup](../docs/CONTRIBUTING.md#cleaning-up-an-agent-worktree).

The hook's UI checks use the same worktree-specific output directory. Ordinary
`cargo run` still uses the shared directory and is not managed by this helper.
No persistent environment, Cargo configuration, service or startup entry changes.
Builds and test compilation inherit the machine-local Cargo `build.rustc-wrapper`
and inner cache configuration: use the existing crabfarm wrapper outside these
worktree outputs, not a replacement direct cache wrapper. Tests themselves run
locally; crabfarm distributes only eligible compiler work with normal fallbacks.
Farm data remains shared unless you explicitly set a process-local `CRABFARM_HOME`
before Start; custom homes do not offer startup controls. UI isolation does not
automatically create or join a farm.

The shared, unmanaged **debug** executable is:

```text
O:\CodingCache\cargo-target\crabfarm-selfhost\debug\crabfarm-ui.exe
```

The current local **release** destination is
`O:\CodingRepos\crabfarm\release\crabfarm-ui.exe`, beside `crabfarm.exe`,
`crabfarmd.exe` and `cargo-crabfarm.exe`. The root `/release/` directory is
gitignored. Build in the external worktree-isolated target directory and copy the
executables there; retain the external build cache. See
[local release build instructions](../docs/RELEASING.md#local-release-builds-on-the-owner-windows-pc).
Older `cargo-target\crabfarm\release` paths are historical, not the current
release destination. Other machines should use their own machine-local Cargo
configuration.

## Scope

Pages use compact theme-aware cards and quieter secondary metadata. Overview
keeps readiness and its live chart visible at the minimum 640×520 size. Machines
prioritizes capacity and health, with connection/toolchain details expanded on
demand. Cache separates storage, reuse and clearing; Settings groups appearance,
capacity, startup and Cargo integration. Cargo routing appears directly below Machines,
groups its three explicit steps with setup diagnostics, and keeps inverse actions
beside the action they undo. A compact readiness summary and setup-check action stay
above the fold; verification results sit with their action, and diagnostic findings
put problems first with severity labels and repair hints. Safety warnings and
confirmations remain visible; unavailable cache-hit counts are shown as a dash.
Read-only text can be selected by dragging (or double-clicking a word), then
copied with Ctrl+C on Windows/Linux or Cmd+C on macOS. This includes status
messages, machine details, activity, diagnostics and dialog explanations.
Buttons remain clickable controls; invitation codes use the explicit Copy code
button rather than general text selection.

The bottom-left status bar shows the package version and build channel. `stable`
requires a clean Git checkout at a matching `v<version>` tag with no prerelease
suffix. All other builds show `dev`, even with `--release`; missing Git metadata
also defaults to `dev`. The channel is captured at build time.

- Overview: readiness, available remote capacity, one attention indicator, and a
  live three-minute stacked chart of local, delegated and serving-peer jobs on
  this node. Uses three-second focused status polling, stores at most 60 samples
  in memory, and leaves missing samples blank. Short jobs between polls can be missed.
- Machines: peer status, host compatibility, serving slots, toolchains/targets.
- Activity: recent submitted jobs with local/remote destination, cache reuse,
  status, UTC submission date/time, elapsed time and local fallback reason.
  Metadata persists for seven days, capped at 10,000 jobs, in owner-only
   `activity.json` in the node data directory; the UI shows 100 jobs per page in
   a compact, column-aligned table (scroll horizontally in narrow windows).
   Crate-name search is case-insensitive; destination and status filters apply
   to all retained jobs before pagination. Changing filters returns to the newest
   matching page; Clear filters restores the full history.
  Summary counters remain node-wide since restart, not per-build statistics.
  Jobs bypassing the node are not recorded.
- Cache: local usage measured automatically while the page is open, an
  **Open cache folder** action, live hits, confirmed local cache clearing.
- Cargo routing: three steps (install dispatcher, enable a repository, check
  routing). Choose a repository/worktree directory with the native folder picker,
  or type an absolute path. Install/remove and repository enable/disable require
  confirmation and run on the background worker.
  Windows install prepends user PATH; Unix prints a setup line without editing
  profiles. The dispatcher is `cargo` only; the `crabfarm` command is added to
  PATH separately with `crabfarm path add`. Checks use this app's PATH and never imply shell aliases or absolute
  IDE Cargo paths were verified. Restart this app after PATH setup, then check in
  the agent's terminal with `crabfarm route status` too. The Diagnostics section
  runs existing Doctor checks explicitly and shows findings and hints without repairs.
- Settings: read-only capacity, a **Build mode** radio group (**Automatic**,
  **Prefer remote**, or **Prefer local**), explicit startup enable/disable, and light/dark/system theme
  controls. Prefer remote sends eligible jobs to the best peer with a free slot;
  Automatic scores free slots and upload cost (ties go local). Prefer local uses
  a free local slot first, then spills eligible jobs to peers when local slots
  are full. Existing `prefer_remote` configuration remains supported when no
  explicit `build_mode` is set. Changes
  preserve other configuration and comments in the current data home's
  `config.toml`. Restart the node to apply them; saving does not interrupt builds
  or automatically start/stop the node. Remote eligibility and local fallbacks
  are unchanged.
- Setup: create/join, CA-holder invitations with a user-entered reachable address.
  Already configured machines have **Join another farm…** on the Machines page. Stop
  the node first, enter a code from the destination farm's creator, then confirm
  **Leave and join**. The old identity is backed up under `left-farms`; if joining
  fails it is not restored automatically. Leaving the creator also removes its
  ability to issue invitations for the old farm. Startup settings are unchanged,
  and the node is not started automatically.
  Invitations are available in Machines and emphasized in Overview while no remote
  machines are connected. The dialog explains setup/creator requirements rather
  than disabling its entry button. Codes can be generated before starting the
  creator node; it must be running when the other machine joins.
- Node controls: explicit start/stop and authenticated shutdown.
- Windows: closing or minimizing hides the app to a tray icon. Left-click opens
  the UI; only right-click shows the menu. The menu includes Open, shortcuts to
  Overview, Machines, Cargo routing, Activity, Cache and Settings, Refresh status,
  and Quit app (keep node running). Page shortcuts preserve any open dialog.
  If the tray cannot be created, both buttons behave normally.
  On macOS/Linux closing exits normally; tray support there is not implemented.
  Exiting never stops the independent node.

Identity setup does not start a node or install startup entries automatically.
Cargo-config enablement (`crabfarm enable`), advanced configuration, Doctor repairs
and diagnostic export remain in the CLI. The UI has no remote administration API.

Blocking operations run in one background worker, not on the render thread.
Status refreshes every three seconds while focused. A foreground timer drains
worker and tray events independently of rendering, including while hidden.
Credentials stay in Rust;
join codes are concealed, never logged and cleared on submission or dialog
closure. Generated codes expire from the UI after ten minutes. Code buffers use
zeroize on clearing/drop. The masked join-code editor is cleared and destroyed
on submit/close, but GPUI Component's internal text/undo buffers are not
zeroizing. Generated invitation codes are never placed in editable input history.
Explicit copying places the code on the OS clipboard;
the app does not clear or overwrite the user's clipboard afterwards.

## Code organization

- `main.rs` only boots Kit and opens the application window.
- `assets.rs` composes the application asset source: the two tab icons Kit's
  default component bundle omits (`activity`, `route`) plus that bundle. A unit
  test loads every tab's icon, so a mapping to an unembedded SVG fails the
  suite instead of drawing blank.
- `dashboard/mod.rs` owns input entities, action dispatch, the update timer and
  native tray integration. `dashboard/view.rs` owns dashboard composition and
  focused tab rendering methods.
- `dashboard/dialogs.rs` owns modal layout and dialog open/submit/close handling,
  including focus and destruction of the masked join-code editor.
- `state.rs` owns worker replies, polling, busy state, and invitation expiry.
- `worker.rs` owns the bounded request queue and worker thread. Its handler is
  injected at the dashboard composition boundary; state does not call backend
  operations. Tests use isolated queues or fake handlers, never the real farm.
- `backend.rs` owns blocking farm operations. Startup reads and changes share a
  guard that refuses custom data homes before accessing the OS startup entry.
- `model.rs` contains framework-independent capacity, theme, and close policies.

## Checks

Kit headless checks use the production dashboard and window root with a fake
backend request queue, no polling worker, and no native tray. They never read
the real farm or execute setup, cache deletion, node, or startup operations.
Run them with:

```sh
cargo test --locked --manifest-path ui/Cargo.toml headless_tests
```

These checks observe layout and accessibility state and dispatch real Kit
pointer/keyboard events. They are not pixel screenshots: Kit's Windows backend
does not provide the offscreen renderer used by its macOS/Linux rendering suite.
Native tray/icons, OS clipboard/IME, and GPU appearance need desktop acceptance.
Coverage includes all six tabs at 1440×900, 1080×760 and 640×520, centered content
and confirmation overlays, background-action blocking, setup focus/editing and
masked submission, and theme switching after resize and display-scale changes.
Text-selection regressions dispatch real drags and copy shortcuts for status
and diagnostic text, check that diagnostics stay read-only, and keep revealed
invitation codes outside general selection while exercising Copy code.
Additional regressions check cache-action blocking while busy, setup cancellation
and password-editor recreation, stop/startup confirmation routing, and invitation
cleanup on cancellation (including replies received after the dialog closes).
Coverage also includes dialog reopening before a cancelled invitation reply,
rejected submissions retaining input state, worker disconnection, rate-limited
focus-only polling, and invitation expiry while inactive. Time-policy tests use
explicit timestamps instead of sleeping. State and transport regressions run
as part of the full UI test command, alongside the headless window tests.
The sidebar pins setup/node controls above the status bar, with
independently scrolling navigation. Status refreshes automatically while focused,
and on demand from the tray menu. Regression coverage keeps setup reachable
without scrolling or overlapping a populated status bar at the minimum size.
Settings scrolling is exercised in both directions at the minimum size while
sidebar actions stay fixed. The check caught a stretched content wrapper that
clipped lower settings without producing a scroll range.
The minimum-size setup test caught a 540 px dialog overflowing a 520 px window;
the dialog is now height-bounded and scrollable.
A Windows adapter regression checks that direct minimization (used by GPUI's
caption button) and the system Minimize command both request close-to-tray,
while normal resize/maximize events do not.

The tray/window icon has a small-size crab source at `ui/icons/tray.svg`.
Its checked-in 32×32 RGBA bitmap is embedded directly by the Rust app. Regenerate
it with ImageMagick after editing the source:

```sh
magick -background none ui/icons/tray.svg -resize 32x32 -depth 8 rgba:ui/icons/tray.rgba
magick -background none -density 768 ui/icons/tray.svg -define icon:auto-resize=256,128,64,48,32,16 ui/icons/tray.ico
```

Windows builds embed `tray.ico` as the executable's Explorer/shortcut icon through
`build.rs`. Regenerate both icon files when changing the artwork.

```sh
cargo test --manifest-path ui/Cargo.toml
cargo clippy --manifest-path ui/Cargo.toml --all-targets -- -D warnings
```

The UI policy tests check stale/offline/refusing/incompatible/failing capacity,
empty farms, overcommitted slot reports, explicit/system theme selection and
tray-versus-Quit policy. No node is started or farm joined
by launching these tests or merely opening the UI.
