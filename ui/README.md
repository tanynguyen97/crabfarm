# crabfarm native desktop companion

An optional **Rust-only UI** using exact-pinned iced 0.14.0 with default features
disabled and the tiny-skia software renderer. Wgpu is not enabled.
There is no HTML, CSS, JavaScript,
Tauri, browser engine, WebView2, npm dependency, or frontend build step. The CLI
and daemon do not depend on the GUI toolkit.

Presentation tokens live in `src/dashboard/style.rs`: cool neutral surfaces,
orange default primary actions and selected navigation, ink light-mode text, section
cards, outlined navigation icons and shared control/input styles. Bundled Inter
4.1 supplies regular body text, medium control labels and semibold headings in
both themes. **Settings > Appearance > Main color** offers Orange (default),
Blue, Teal and Violet. The main color updates the crab beside the crabfarm name,
actions, selected navigation, choices, input highlights and keyboard focus. The
crab retains its folded shading, eyes and green seedling in both themes. Both the
main color and System/Light/Dark choice apply immediately and are saved for next time in the
current data home's `ui-appearance.conf`, separately from node configuration.
Appearance and minimize-to-tray explanations are attached to their controls as
hover tooltips instead of standalone paragraphs. Cache Apply/reuse/clear and
capacity/scheduling controls also carry explanatory tooltips; current values,
unavailable states, security warnings and destructive-policy caveats remain visible.
Instances sharing a data home share the saved preference; an open instance keeps
its current selection. System follows OS theme changes. Typography remains
28 px page titles, 18 px section headings, 14 px body text and
12 px captions. The static font files and SIL Open Font License live in `fonts/`;
no system installation or runtime download is needed. Blue local, teal delegated
and amber serving chart marks share theme-aware tokens with their legend. The
matching tab icon appears beside both the sidebar label and the selectable page
title, as in the legacy GPUI layout. Contrast tests cover enabled text and controls in both light and dark, including hovered and pressed actions.
Action groups wrap with consistent row
spacing so routing, scheduling and filtering controls fit compact cards.
Slim theme-aware scrollbars have transparent tracks and disappear when content
fits. Compact navigation keeps all four main links visible; the chart's labeled color
legend shows a dash rather than inventing counts when live status is unavailable.
The headless software-rendering test draws all main pages and Settings subtabs in both themes. Set a
process-local `CRABFARM_UI_PREVIEW_DIR` to an existing directory when running
`styled_pages_render_in_light_and_dark_without_a_window` to save synthetic-fixture
1080×760 and 640×520 RGBA previews (four bytes per pixel), including every
dialog variant in both sizes; filenames include the dialog/action, dimensions,
theme and main color. Settings previews cover all four main colors; the full dialog
matrix uses the default Orange accent.
Dialogs keep the page and sidebar at their normal brightness while blocking
background mouse and keyboard input. Rendering tests check background brightness
and opaque dialog surfaces in both themes. Partial-redraw regression tests cover
every dialog variant so repeated cursor/hover updates cannot darken the\nbackground. No live farm data is included.

The feature-parity audit against the final GPUI implementation (`ee69576^`)
restores aligned Activity rows that share the card width without a horizontal table
scroller, contextual
Overview setup guidance and an invitation above the chart, diagnostic attention
counts and human-readable severity labels, search while background work is busy,
and tray page shortcuts that preserve an open dialog and its inputs. Activity
headers and failed/disconnected states are visually distinguished without losing
read-only cell selection. Native accessibility, OS clipboard/IME and tray/window
acceptance remain separate checks; headless tests do not establish full native parity.
The second audit restores repository/address placeholder examples and explicit
cancel-to-stop guidance in the farm-switch dialog while its Continue action is blocked.
The third audit restores button Tab/Shift+Tab focus, a themed focus outline and
Enter/Space activation. Disabled actions and the entire modal background are
excluded from keyboard traversal/input. Synthetic widget-event tests cover
activation and focus-tree isolation; native keyboard/accessibility acceptance
still requires desktop testing.

Idle 100 ms transport checks are filtered before reaching iced: only worker/tray
notifications and due status/cache/invitation deadlines emit updates. Status still
polls every three seconds, including while unfocused or hidden, with fast
worker/tray response. Ignored window/keyboard events do not become redundant
application messages. Activity uses 25-row pages (150 data-cell editors instead
of 600), retaining filters, paging and selectable metadata. Software rendering
and unoptimized worktree builds still have runtime costs; no measured speedup is
claimed without native profiling.

The **Repositories** tab lists remembered repositories together. Click **Remote Build…**
on a saved repository to open setup directly. Expand **Actions** on a row for its
**Enable repository…** / **Disable repository…**, **Check only**, **Set up & repair**,
**Test repository…** and **Test demo worktree…** buttons. Actions use that row's
path directly, without a Select repository button or Selected badge. Routing
changes and compile tests keep their confirmations. Unavailable repositories
cannot run these actions; all card actions are disabled during foreground work.
**Set up & repair** may install the Cargo dispatcher (updating user PATH on Windows)
and enable the repository and all its worktrees. Only use it for trusted repositories;
restart terminals and this app after PATH changes.

**Settings > Machine setup** offers **Check machine** and **Run maintenance**
(check setup, apply supported node/connection fixes, and recheck). Both ignore the
selected repository. Machine findings appear in **Diagnostics**. Repository checks
and repairs show results inline under the folder controls or the clicked row.
**Check only** is read-only. Healthy checks and repair hints live under **Show
details**. The **Repository** section shows registration status and a confirmed
**Enable repository** or **Disable repository** action, depending on current status.
Enabled registration stays green rather than disappearing with the global notice;
dispatcher, PATH and bypass problems are shown separately. Installation/removal
live in the visible **Cargo dispatcher** section in Machine setup, with their
existing confirmations and an explanation of their machine-wide scope.

**Build placement (rustc wrapper)** schedules eligible compiler jobs. It does
not choose how a repository dispatches Cargo. **Repositories** shows
Not routed, Wrapper routing, or Remote Build and the saved coordinator. For
Remote Build, choose a coordinator to automatically verify admission,
toolchain and profile, then **Apply Remote Build route**. Refused checks show
the coordinator's reason. The check sends no
workspace files and does not guarantee future availability. The route covers all
current and future worktrees, but each needs its own `[[remote_workspaces]]`
approval; the selected worktree's state is shown separately. Supported `build`,
`check`, `test` and `clippy` invocations run on the coordinator and fail without
local fallback if it cannot build. See [DESIGN](../docs/DESIGN.md#repository-scoped-cargo-routing).
Startup has its own Settings subtab. Farm creation/joining still uses its dedicated dialog. All maintenance runs on the background worker;
changing the selected folder clears previous repository check results.

Machines opens with connected peers, compatible available remote slots, serving
jobs and offline peers, followed by the farm map by default. **Hide farm map**
collapses the map. Its node tiles have equal heights; the owner has a soft accent
background and border. Hover a node name to see its full text.
Machine cards show the node's reported crabfarm version, role, connection and
work-admission badges, capacity metrics, and slot utilization bars. Versions are
not shown on the farm map. This machine remains visible while stopped, with node
and build-settings shortcuts. **Connection & toolchains** reveals peer addresses
and node IDs even while offline, plus installed toolchains when online. The two
direction panels explain why a test is ready or blocked and retain separate last
outcomes and elapsed times after a disconnect. **Run test** / **Test again** runs a
tiny actual remote Rust compile and verifies returned metadata. Use updated nodes
on both ends; each destination needs the source's Rust compiler build and host
target installed. Invitations appear for farm owners; members see how to request one.
Tests use normal serving slots, stop after 90 seconds, and report busy, offline,
paused, unsupported or failed states without a local fallback. They do not touch
project files or retain fixture inputs/results. The destination records the
fixture in Activity as `crabfarm_machine_test`.

## Run

Run `crabfarm ui` with the companion installed beside the CLI to open a detached
UI and return immediately to your terminal. Repeating the command restores the
existing window, including one hidden in the desktop tray. `crabfarm ui --quit`
asks a running companion to exit and waits (bounded) until it has released its
instance; setup and the uninstaller use it so a tray instance started at sign-in
cannot hold the installation folder. Direct `crabfarm-ui`
launches use the same singleton guard. Each executable/data-home pair has one
instance; separate worktree builds or explicit `CRABFARM_HOME` values stay
independent. Opening the UI, including restoring it from the tray or launching it
again, requests the companion daemon if a farm identity exists and the node is
stopped. The UI checks readiness and reports a failed or unconfirmed start.
Stopping the node does not cause status polling to restart it. Opening the UI
does not change sign-in startup settings.

### Crash diagnostics

Every UI process writes a bounded (256 KiB) `logs/ui-<pid>.log` under the
crabfarm data directory. Records include UTC Unix timestamps, startup,
window/tray lifecycle, clean exit and classified iced startup/runtime errors.
Rust panics record a fixed marker. Update records distinguish checks, manual and
automatic installs, their outcomes, and UI relaunch attempts. Records omit paths,
input fields, environment values, panic payloads and backend error text. Logging is best-effort:
allocation failure, native crashes or forced termination may leave only startup
or the last lifecycle record. Absence of a clean-exit record is a clue, not proof
of a particular crash cause.

The Windows worktree launcher also starts a read-only exit observer (up to 24
hours). `Status` reports the last exit code when captured; per-run
`ui-exit-<pid>-<start>.json` records live in that worktree's isolated build directory.
This observes only the recorded PID/start time/executable; it never restarts or
terminates the UI/node. A nonzero code distinguishes process failure from hiding
to tray; launcher Stop is forced termination, not a crash. A process that exits
before the observer attaches, or after its timeout, may have no exit record.

The companion has migrated to **iced with software-only rendering (tiny-skia)**.
See [the decision and local build measurements](../docs/UI-TOOLKIT-DECISION.md).

From the repository root, with the pinned Rust toolchain:

```sh
cargo build
cargo run -p crabfarm-ui
```

The UI is a non-default member of the root workspace and uses the root
`Cargo.lock`. Its backend dependency is `crabfarm-management`, not the application
facade or node runtime. Ordinary root builds do not compile GUI dependencies.

The app draws a native software-rendered desktop window, without WebView2 or a
GPU requirement. Linux builds need native X11/Wayland and font dependencies,
not WebKitGTK; folder picking uses the XDG portal. Windows release builds do not
require the HLSL compiler (`fxc.exe`). No installer, service or persistent
environment setting is changed by building the UI.

The worktree helper builds the CLI and daemon beside the UI for setup and maintenance.
Put `crabfarm-ui` beside `crabfarm` and `crabfarmd` to use Cargo routing, node-start and sign-in startup
controls. Both manifests inherit the same machine-local target directory when
configured, so development binaries are normally already side by side. Release
archives include the companion on Windows, macOS and Linux; `install.sh` installs
it on macOS/Linux. On macOS it ships as a standalone executable, without an `.app`
bundle. The Windows setup installer does not yet include the companion.

### Development build location on the owner Windows PC

For build-only updates from committed **local `main`**, run in PowerShell 7.4+:

```powershell
./scripts/dev-watch.ps1          # initial build, then poll main every 10 seconds
./scripts/dev-watch.ps1 Once     # build current main once, unless already published
./scripts/dev-watch.ps1 Status   # print the last successful snapshot's JSON
./scripts/dev-watch.ps1 Stop     # stop this checkout's dev processes and watcher
```

The watcher does not fetch/pull, include uncommitted edits, launch applications,
restart nodes, install anything, or touch `release/`. Before each build it stops
this checkout's dev executables, including its dev node and UI. Stop the foreground
watcher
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
`latest.json`, which contains the commit, directory and UTC build time. Each build
stops this checkout's dev executables before Cargo starts and refuses
to proceed if any remain. Publication still rejects binaries started during a build
and retries with backoff. Legacy snapshots are migrated on startup; any still in
use are retained
until their processes exit. Build diagnostics overwrite `latest.build.log`; watcher messages do not print
compiler diagnostics. Archived sources have no Git identity and report UI channel
`dev`, even when main is tagged. The build channel does not choose a different
farm data home. A protocol-9 dev UI can read live status and activity from a
protocol-7 or protocol-8 node through the restricted authenticated observer; compiler
submissions and Stop/Restart still require matching protocols. Other protocol
pairs remain incompatible. The watcher builds committed main, so fixes in a
worktree appear in its output only after they reach main. The Startup launcher runs
a Windows PowerShell supervisor that starts the PowerShell 7.4 worker and restarts
it after an unexpected exit; `Stop` also prevents a pending restart. Archived sources and old logs are cleaned after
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
before Start; process-only homes differing from the sign-in home do not offer
startup controls. On Windows, an override matching the persistent per-user
`CRABFARM_HOME` remains eligible for startup controls. UI isolation does not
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
demand. Settings has subtabs beneath its heading for **Appearance**, **Builds**,
**Machine setup**, **Cache**, **Startup**, and **Updates**. Appearance contains theme, main color
and window behavior; Builds contains capacity, scheduling, proc-macro input policy,
and **Remote Build hosting**. Configure hosting on the coordinator
machine using the single **Host Remote Builds** switch and click **Apply** to
update the running node. Hosting permits retention, crates.io downloads and
worker delegation when their prerequisites are met. A stopped node uses the
saved setting at its next start. The UI shows reported active hosting separately
from the saved setting and shows unknown when an older node doesn't report it.
Subtabs wrap in compact windows and remember the
selected section and unapplied edits during the session. A compact readiness summary and setup-check action stay
above the fold; verification results sit with their action, and diagnostic findings
put problems first with severity labels and repair hints. Safety warnings and
confirmations remain visible; unavailable cache-hit counts are shown as a dash.
Read-only text can be selected by dragging (or double-clicking a word), then
copied with Ctrl+C on Windows/Linux or Cmd+C on macOS. This includes status
messages, machine details, activity, diagnostics and dialog explanations.
Buttons remain clickable controls; invitation codes use the explicit Copy code
button rather than general text selection.

Status notices disappear after eight seconds and errors after fifteen seconds;
the empty strip collapses. New messages get a fresh reading window, while silent
refreshes preserve the existing deadline. Start/restart requests change to a
completion notice when live status confirms readiness, or a warning after thirty
seconds without confirmation. Cache-folder progress lasts until the operation
replies. Expiry works while hidden; detailed diagnostic reports stay on their page.

The bottom-left status bar shows the package version and build channel. `stable`
requires a clean Git checkout at a matching `v<version>` tag with no prerelease
suffix. All other builds show `dev`, even with `--release`; missing Git metadata
also defaults to `dev`. The channel is captured at build time.

**Settings → Updates** checks stable releases automatically on complete stable
builds using the sign-in data home, including portable and Cargo locations. You
can install explicitly or opt in to automatic installation and UI restart when
the node is stopped or has been idle for five minutes during the current session.
The node checks for new work again before stopping. Updates verify the
download, stage and replace the complete installation, and attempt to restore
the previous files on failure. Portable builds replace the four Crabfarm binaries
in their current folder without changing installer registration or unrelated files.
Development builds and independent data homes are not updated. Windows desktop updates currently use
the x86-64 setup; ARM64 portable archives remain manual.

- Overview: readiness, available remote capacity, one attention indicator, and a
  three-minute chart of local, delegated and serving-peer jobs on this node.
  Each group shows the peak concurrent count for each category during a
  three-second interval, including short jobs between UI refreshes. Category
  peaks may occur at different times; serving includes reserved slots. The node
  keeps 60 intervals in memory until it restarts. Older nodes show labelled
  instantaneous samples that can miss short jobs. Hover a nonempty group to see
  its values; missing intervals stay blank. Session counters group local routing
  decisions, remote results, work served for peers and cache lookups. They may
  overlap and do not include wrappers that bypass the node. View activity opens
  Activity, where the retained seven-day job history is available with live status.
- Machines: peer status, host compatibility, serving slots, toolchains/targets.
- Activity: recent submitted and served jobs with repository name, crate name,
  local/remote destination, cache reuse,
  status, UTC start date/time, elapsed time and local fallback reason. Served jobs
  show `Serving` and the requesting machine and have a separate Serving filter.
  Metadata persists for seven days, capped at 10,000 jobs, in owner-only
   `activity.json` in the node data directory. The UI requests history only while
   Activity is focused and reuses it until the node reports a change. Older nodes
   still work and return full history on each focused refresh. The UI defaults to 20 jobs per page,
   with 50, 100, 200 and 500 also available through Per page, in
   a compact, column-aligned table that fits the card without horizontal scrolling
   (crate names wrap and grow the row; other narrow cells truncate and long local
   reasons use a smaller size). Text remains selectable for copying; wheel and
   trackpad gestures over any column scroll the page rather than the cell.
   Crate-or-repo-name search, destination/status dropdowns and Clear filters share one
   row (scroll horizontally in narrow windows). Search is case-insensitive and matches
   either the crate name or the repository name; filters apply
   to all retained jobs before pagination. Changing filters returns to the newest
   matching page; changing Per page also returns to the first page. Clear filters restores the full history.
  Summary counters remain node-wide since restart, not per-build statistics.
  A grouped horizontal bar chart compares Remote (sent to peers), Local (own
  compiles) and Serving (compiled here for peers) on one seconds-per-job scale.
  Rust source-size bands split at 64 KiB, 1 MiB, 16 MiB and 256 MiB; the final
  **256 MiB+** bucket combines all larger sizes. Empty buckets stay visible.
  Labels show seconds and job counts; hover for average source size. Older nodes'
  combined 1 MiB+ counters appear separately when present. Serving size estimates
  use the validated package input manifest, avoiding reads of submitter paths on
  the serving machine. Jobs without a size estimate are counted separately.
  Remote and Serving times include returned outputs; queueing, input upload,
  failures and cache replays are excluded. Serving samples require successful
  execution and delivery, without observed disconnection; wrapper acceptance is
  only known on the submitting node. Stats begin with new jobs after updating the
  node and reset on restart. Size does not measure compiler complexity.
  Jobs bypassing the node are not recorded.
- Settings > Cache: local usage measured automatically while the page is open, an
  **Open cache folder** action, the selectable absolute storage path, live hits,
  and confirmed local cache clearing. **Change cache folder…** lets you browse
  for an empty folder or enter an absolute path to a new one, then review the
  destination and choose **Migrate existing results** (default) or **Start empty**.
  Stop the node and finish active builds first. Migration copies and verifies
  encrypted results before saving the location; the original folder is retained.
  Start the node when the change finishes. A failure keeps the old location;
  saving can fail after the verified destination has been prepared. Allow enough
  free space for the full cache, and remove the original manually only after
  confirming the new cache works. This relocates compile results, not farm data,
  sandboxes or other compiler caches.
- Install the dispatcher in Settings > Machine setup. In Repositories, choose a
  repository/worktree directory with the native folder picker,
  or type an absolute path. Install/remove and repository enable/disable require
  confirmation and run on the background worker.
  Windows install prepends user PATH; Unix prints a setup line without editing
  profiles. The dispatcher is `cargo` only; the `crabfarm` command is added to
  PATH separately with `crabfarm path add`. Checks use this app's PATH and never imply shell aliases or absolute
  IDE Cargo paths were verified. Restart this app after PATH setup, then check in
  the agent's terminal with `crabfarm route status` too. The Diagnostics section
  runs existing Doctor checks explicitly and shows findings and hints without repairs.
- Settings > Appearance: light/dark/system themes, an Orange (default), Blue, Teal
  or Violet main color, and window behavior. Appearance is saved across restarts.
- Settings > Startup: a **Startup at sign-in** checkbox with confirmation before
  enabling or disabling startup. Canceling keeps the current state.
- Settings > Builds: editable capacity with **Apply** and a **Build mode** radio group
  (**Automatic**, **Prefer remote**, **Prefer local**, or **Adaptive**).
  Prefer remote sends eligible jobs to the best peer with a free slot;
  Automatic scores free slots and upload cost (ties go local). Prefer local uses
  a free local slot first, then spills eligible jobs to peers when local slots
  are full. Existing `prefer_remote` configuration remains supported when no
  explicit `build_mode` is set. Changes
  preserve other configuration and comments in the current data home's
  `config.toml`. Mode changes and capacity Apply update the running node immediately;
  saving does not interrupt builds or automatically start/stop the node. Remote eligibility and local fallbacks
  are unchanged.
- Setup: create/join, CA-holder invitations with a user-entered reachable address.
  Already configured machines have **Join another farm…** on the Machines page. Stop
  the node first, enter a code from the destination farm's creator, then confirm
  **Leave and join**. The old identity is backed up under `left-farms`; if joining
  fails it is not restored automatically. Leaving the creator also removes its
  ability to issue invitations for the old farm. Startup settings are unchanged.
  Creating or joining a farm does not start the node; opening the UI later
  requests it when it is stopped.
  Invitations are available in Machines and emphasized in Overview while no remote
  machines are connected. The dialog explains setup/creator requirements rather
  than disabling its entry button. Codes can be generated before starting the
  creator node; it must be running when the other machine joins.
- Node controls: **Start node** when stopped; **Stop/Restart node** when running
  opens a modal with **Stop**, **Restart**, and **Cancel**. Restart waits for
  authenticated shutdown to finish before requesting a start. Cancel leaves the
  node running, and these controls do not change startup settings.
- Windows, macOS and Linux: closing hides the app when a tray is available.
  The tray menu offers **Open Crabfarm UI** (bold on Windows), shortcuts to
  Overview, Machines, Activity and Settings, and a disabled **Status: Running**
  or **Status: Stopped** line above **Refresh status**. Quit reads **Quit app
  (keep node running)** while the node is running, or **Quit app (node stopped)**
  otherwise. These labels follow the latest status snapshot. Page shortcuts
  preserve any open dialog. On Windows/macOS, left-click opens the UI and
  right-click shows the menu. Linux uses the desktop's StatusNotifier tray:
  activation opens the UI, and the desktop controls how the menu is shown.
  Linux needs a session D-Bus and a StatusNotifier host (for example KDE Plasma
  or GNOME with the AppIndicator extension). If no tray host is available,
  closing exits normally. If the Linux tray host disappears while the app is
  hidden, the window is restored. No extension is installed automatically.
  Minimizing uses normal window behavior on macOS/Linux. Windows Settings has
  a **Minimize to tray** checkbox, off by default; it applies immediately and
  is saved alongside theme and color. Without a tray, minimizing stays native.
  Exiting never stops the independent node.

Identity setup does not start a node or install startup entries automatically.
Cargo-config enablement (`crabfarm enable`), advanced configuration, Doctor repairs
and diagnostic export remain in the CLI. The UI has no remote administration API.

Blocking operations run in one background worker, not on the render thread.
Status refreshes every three seconds, including while unfocused or hidden. A
foreground timer drains worker and tray events independently of rendering,
including while hidden.
Credentials stay in Rust;
join codes are concealed, never logged and cleared on submission or dialog
closure. Generated codes expire from the UI after ten minutes. Code buffers use
zeroize on clearing/drop. The masked join-code editor is cleared and destroyed
on submit/close. Application and input-message buffers use zeroize, but iced's
internal transient text buffers do not guarantee zeroization. Generated
invitation codes are never placed in editable input history.
Explicit copying places the code on the OS clipboard;
the app does not clear or overwrite the user's clipboard afterwards.

## Code organization

- `main.rs` boots the iced daemon. `dashboard/mod.rs` opens the window, owns
  inputs, typed messages/actions, subscriptions and native tray integration.
- `dashboard/view.rs` composes the four main pages, Settings subtabs, read-only text editors and charts.
  Presentation blocks carry typed actions, never backend calls.
- `dashboard/dialogs.rs` owns modal layout and dialog open/submit/close handling,
  including focus and clearing/removal of the secure join-code editor.
- `state.rs` owns worker replies, polling, busy state, and invitation expiry.
- `worker.rs` owns the bounded request queue and worker thread. Its handler is
  injected at the dashboard composition boundary; state does not call backend
  operations. Tests use isolated queues or fake handlers, never the real farm.
- `backend.rs` owns blocking farm operations. Startup reads and changes share a
  guard that refuses homes differing from the sign-in home before accessing the
  OS startup entry. Windows accepts a matching persistent per-user home. Settings
  explains home mismatches, missing companion daemons and failed status reads
  separately.
- `model.rs` contains framework-independent capacity, theme, and close policies.

## Checks

Iced controller and layout checks use the production dashboard with a fake
backend request queue, no polling worker and no native tray. They never read the
real farm or execute setup, cache deletion, node or startup operations.
Run them with:

```sh
cargo test --locked --manifest-path ui/Cargo.toml dashboard::tests
```

These replace the old Kit-specific tests; they are not a claim of identical
pointer or accessibility coverage. Controller checks cover all tabs, blocking
background actions behind dialogs, rejected submissions retaining inputs,
secret clearing and rejecting edits to read-only metadata.
Renderer-backed layout tests cover all pages/dialogs at 640×520, 1080×760 and
1440×900; real pointer events exercise navigation and modal interception.
Existing state and transport checks retain worker disconnection, background
status polling, cache cadence and invitation expiry/cancellation policies. Time-policy tests use explicit
timestamps instead of sleeping. A Windows adapter regression checks that direct
minimization and the system Minimize command request close-to-tray only when
enabled; disabled minimization and normal resize/maximize events do not. Native
tray/icons, OS clipboard/IME, screen readers,
software-rendering quality, macOS/Linux runtime and fleet DPI/CPU behavior need
desktop acceptance; automated compilation/tests alone do not validate them.

The sidebar pins setup/node controls above version metadata and scrolls navigation
independently. Status remains in a bottom read-only editor. Dialog height is
bounded with a scrolling body and fixed submit/cancel controls. The timer drains
worker replies and expires invitation codes even when hidden, independently of
rendered frames.

The sidebar logo uses the project artwork from `assets/logo.svg`, rendered to
`ui/icons/crab-logo.rgba` at 64×64 and displayed at 34×34 logical pixels. It is
embedded and shared across dashboard refreshes. Regenerate it from the repository
root with PowerShell and ImageMagick (the temporary SVG adds legacy `xlink:href`
support for ImageMagick's SVG renderer):

```powershell
$logoSource = (Get-Content assets/logo.svg -Raw).
    Replace('xmlns="http://www.w3.org/2000/svg"', 'xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"').
    Replace('href=', 'xlink:href=')
$logoTemporary = Join-Path ([IO.Path]::GetTempPath()) "$([guid]::NewGuid()).svg"
try {
    Set-Content -LiteralPath $logoTemporary -Value $logoSource -Encoding utf8
    magick -background none $logoTemporary -resize 64x64! -depth 8 rgba:ui/icons/crab-logo.rgba
} finally {
    Remove-Item -LiteralPath $logoTemporary
}
```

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

Boolean settings use single-row checkboxes with the label beside the tick box,
including **Minimize to tray** and **Startup at sign-in**.
Settings > Builds allows editing **Serving slots**, **Local slots**, and the
**Accept remote jobs** checkbox. Node capacity shows system cores and threads;
hover over the counts for the recommended slot calculation.
Press **Apply** to save and update the running node. Increases admit waiting jobs;
decreases let active jobs finish and delay new starts. Serving slots range from 0 to 128; local slots range from 1 to 128. Build-mode buttons apply immediately as well.
**Proc-macro inputs** offers **Sandbox** (default) and **Strict**. Strict keeps
proc-macro consumers local and bypasses crabfarm result reuse; Sandbox permits
remote consumers but retains the optional external-file tracking gap. Selecting
a policy saves and applies it to new submissions without interrupting active jobs.
Cargo freshness and the inner compiler cache still apply. The UI confirms the
active policy before reporting success.
Cargo build reports are enabled by default and saved under
`<home>/build-reports/history.json`. Each save prunes reports at least seven days
old and evicts oldest reports above 1,000 records or 1 MiB. Process-local
`CRABFARM_BUILD_REPORT=0` disables report printing and saving.
When the node is stopped, settings are saved for its next start. If reload is not
acknowledged (including by an older node), the status message says the values were
saved but could not be applied; update the node and retry Apply. Other configuration
fields still require a restart.

The **Settings > Cache** subtab has live settings for **Compile cache**, **Retain job inputs**,
**Share registry results across worktrees**, **Compiled results limit (GB)** and **Job inputs limit (GB)**. Edit them, then press
**Apply**. Changes persist in `config.toml`
and apply immediately to a running updated node, without interrupting builds.
Limits use whole GB (1,073,741,824 bytes). A zero limit removes unused blobs during
background cleanup; active job inputs remain pinned until the job releases them.
Turning retention off also disables result caching. Turning only compile caching
off preserves existing results for later reuse; **Clear cache** deletes results.
Cache-folder changes still require stopping the node first.

Cache statistics distinguish retained **input reuse** (unique uncompressed blobs
not uploaded to peers) from **compiled-result reuse** (compiler outputs restored
without running rustc). Both reset at node restart. Input reuse counts remote
attempts reaching rustc Started, including compiles that later fail; a cache hit
is not another input-reuse event. The requested input amount appears separately
with a tooltip: it is unique content requested by peers before compression, not
measured network traffic. Large input amounts use GiB or TiB. Unsupported
telemetry displays unavailable.

Worktree sharing is on by default (`cache_worktrees = true`) for eligible registry
libraries on Windows x86-64 MSVC with Rust 1.100+. Stable compiler paths can
change debug info and other artifact path representations. Turn sharing off in
Settings > Cache or set `cache_worktrees = false`. Physical worktree outputs
remain separate and diagnostics/dep-info point at the current requester. The
first implementation keeps registry source paths exact and excludes proc-macro
closures, generated files, native inputs and ambiguous/user remaps. Local fallback
and node-absent builds use the same policy. Cargo-fresh builds add no hits and do
not apply a newly selected policy until rebuilt. All farm executables must speak
protocol 10; cache format 3 starts with fresh indices. Changing the setting does
not upgrade executables, restart other nodes, clean outputs or clear caches.
